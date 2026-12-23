//! `zuse login` / `zuse logout` / `zuse status` — the standalone account surface.
//!
//! These commands work on the account saved in `{data_dir}/account` (the same
//! sign-in the app uses) and exit. While an engine is running it owns the
//! session (refresh tokens rotate on every refresh), so login and logout take
//! the same data-dir lock the engine holds and refuse politely when it is busy.

use zuse_engine::account::Account;
use zuse_engine::{EngineConfig, InstanceLock};

#[derive(Debug, PartialEq, Eq)]
struct AccountStatus {
    mode: &'static str,
    auth: String,
    healthy: bool,
}

/// Signed out works in the local workspace; signed in works in the selected
/// workspace. Both are healthy; only a damaged saved session needs attention.
fn account_status(
    user: Option<&zuse_protocol::UserProfile>,
    workspace: Option<&str>,
    error: Option<&str>,
) -> AccountStatus {
    match (user, error) {
        (Some(user), _) => AccountStatus {
            mode: "signed in",
            auth: format!(
                "signed in as {} (workspace {})",
                user.email,
                workspace.unwrap_or("personal")
            ),
            healthy: true,
        },
        (None, Some(error)) => AccountStatus {
            mode: "on this computer",
            auth: format!("saved sign-in could not be read: {error} — run `zuse login`"),
            healthy: false,
        },
        (None, None) => AccountStatus {
            mode: "on this computer",
            auth: "signed out (optional; chats stay on this computer)".into(),
            healthy: true,
        },
    }
}

fn open_account(config: &EngineConfig) -> anyhow::Result<Account> {
    Account::open(&config.data_dir).map_err(|error| anyhow::anyhow!(error.to_string()))
}

/// `zuse login`: sign in through this machine's browser and exit. With
/// `--no-browser`, print the address to open instead of opening it.
pub async fn login(config: EngineConfig, no_browser: bool) -> anyhow::Result<()> {
    std::fs::create_dir_all(&config.data_dir)?;
    let _lock = engine_lock(&config, "sign in")?;
    let account = open_account(&config)?;
    if let Some(user) = account.status().user {
        println!("Already signed in as {}.", user.email);
        println!("Run `zuse logout` first to switch accounts.");
        return Ok(());
    }
    let mut changes = account.watch();
    let progress = account
        .sign_in_in_browser(None)
        .await
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if no_browser || !zuse_engine::auth::open_browser(&progress.url) {
        println!(
            "Open this address on this computer to sign in:\n\n  {}\n",
            progress.url
        );
    } else {
        println!("Finish signing in in your browser.");
    }
    loop {
        let status = account.status();
        if let Some(user) = status.user {
            println!("\nSigned in as {}.", user.email);
            return Ok(());
        }
        if status.login.is_none()
            && let Some(error) = status.error
        {
            anyhow::bail!("Sign-in did not complete: {error}");
        }
        if changes.changed().await.is_err() {
            anyhow::bail!("Sign-in did not complete.");
        }
    }
}

/// `zuse logout`: forget the saved account.
pub async fn logout(config: EngineConfig) -> anyhow::Result<()> {
    std::fs::create_dir_all(&config.data_dir)?;
    let _lock = engine_lock(&config, "sign out")?;
    let account = open_account(&config)?;
    let email = account.status().user.map(|user| user.email);
    account
        .sign_out()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    match email {
        Some(email) => println!("Signed out {email}."),
        None => println!("No account was signed in."),
    }
    println!("The next engine start will use the workspace on this computer.");
    Ok(())
}

/// `zuse status`: report the saved account, the workspace a new engine would
/// open, and engine liveness. Exits nonzero only when the saved sign-in is
/// damaged.
pub async fn status(config: &EngineConfig) -> anyhow::Result<bool> {
    let account = open_account(config)?;
    let saved = account.status();
    let workspace = account
        .selected_workspace_id()
        .map(|workspace| workspace.header_value());
    let account = account_status(
        saved.user.as_ref(),
        workspace.as_deref(),
        saved.error.as_deref(),
    );
    println!("Data dir: {}", config.data_dir.display());
    println!("Mode:     {}", account.mode);
    println!("Auth:     {}", account.auth);
    match InstanceLock::holder(&config.data_dir) {
        Some(pid) => println!("Engine:   running (pid {pid})"),
        None => println!("Engine:   not running"),
    }
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], config.ipc_port));
    let ipc = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500));
    println!(
        "IPC:      {} 127.0.0.1:{}",
        if ipc.is_ok() {
            "listening on"
        } else {
            "not listening on"
        },
        config.ipc_port
    );
    Ok(account.healthy)
}

/// The same exclusive data-dir lock the engine holds for its lifetime: taken for
/// the whole login/logout mutation so we never rotate or delete a session out
/// from under a running engine (whose in-memory copy would fight back — the next
/// token refresh re-persists it).
fn engine_lock(config: &EngineConfig, verb: &str) -> anyhow::Result<InstanceLock> {
    InstanceLock::acquire(&config.data_dir).map_err(|err| {
        anyhow::anyhow!(
            "{err}\nCannot {verb} while an engine is running — stop it first \
             (`zuse daemon stop`, or quit the Zuse app), or use the running UI instead."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_out_and_signed_in_are_both_healthy() {
        assert!(account_status(None, None, None).healthy);
        let user = zuse_protocol::UserProfile {
            id: "user_1".into(),
            email: "a@example.test".into(),
            name: None,
        };
        let status = account_status(Some(&user), Some("organization:org_1"), None);
        assert!(status.healthy);
        assert!(status.auth.contains("organization:org_1"));
        assert!(!account_status(None, None, Some("damaged")).healthy);
    }
}
