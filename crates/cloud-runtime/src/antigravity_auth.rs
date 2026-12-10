//! Antigravity's Google sign-in on a cloud machine.
//!
//! The account's sealed grant carries agy's own token file. This module opens
//! nothing else and sends the token nowhere: it writes the file where agy
//! reads it (`~/.gemini/antigravity-cli/…`, 0600, owned by the runtime user,
//! outside the backed-up data folder and the repositories) and points agy at
//! that folder. agy refreshes its access token itself and rewrites the file;
//! a later grant replaces the file only when it carries a different sign-in
//! (a new refresh token), so a refreshed access token is never rolled back.
use crate::grants::{Credential, ProviderBroker};
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use std::{
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;
use zuse_protocol::cloud_auth::{CloudAuthProvider, antigravity};
use zuse_providers::{
    HarnessError,
    credentials::{ChildEnvironment, CredentialResolver},
};

/// What a turn shows when Google no longer accepts the stored sign-in. It
/// points at the account's cloud connection, never the desktop's local login.
pub const SIGNED_OUT: &str = "Sign in to Antigravity again. Google no longer accepts this computer's Antigravity login. Open Settings → Cloud computer → Agent accounts and choose Reconnect next to Antigravity.";

/// The grant source. The guest broker in production; fixtures in tests.
#[async_trait]
pub trait AntigravityCredentialSource: Send + Sync {
    async fn cached(&self) -> Result<Credential>;
    async fn resume(&self) -> Result<()>;
}
#[async_trait]
impl AntigravityCredentialSource for ProviderBroker {
    async fn cached(&self) -> Result<Credential> {
        self.credential().await
    }
    async fn resume(&self) -> Result<()> {
        self.resume_credential().await
    }
}

/// agy's data folder for the runtime user: `$HOME/.gemini`. Refuses a home
/// inside the runtime data folder, which is backed up.
pub fn gemini_home(home: &Path, data: &Path) -> Result<PathBuf> {
    ensure!(home.is_absolute(), "antigravity_home_invalid");
    let gemini = home.join(antigravity::GEMINI_DIR);
    ensure!(
        !gemini.starts_with(data) && !data.starts_with(&gemini),
        "antigravity_home_inside_backups"
    );
    Ok(gemini)
}

/// The cloud machine's Antigravity harness: Google's unmodified `agy acp`
/// in its default app data folder, never updating itself, its sign-in
/// delivered from `broker` into `$HOME/.gemini` before each start.
pub fn harness(
    broker: Arc<ProviderBroker>,
    data: &Path,
    workload: Arc<crate::workload_secrets::Broker>,
) -> Result<zuse_providers::AcpHarness> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("antigravity_home_invalid")?;
    let gemini = gemini_home(&home, data)?;
    zuse_providers::acp::set_signed_out_message(zuse_protocol::HarnessId::Antigravity, SIGNED_OUT);
    let auth: Arc<dyn CredentialResolver> = AntigravityAuth::new(broker, gemini);
    Ok(zuse_providers::AcpHarness::antigravity()
        .with_antigravity_default_app_data()
        .with_credentials(crate::workload_secrets::Credentials::wrap(auth, workload)))
}

pub struct AntigravityAuth {
    source: Arc<dyn AntigravityCredentialSource>,
    gemini: PathBuf,
}

impl AntigravityAuth {
    pub fn new(source: Arc<dyn AntigravityCredentialSource>, gemini: PathBuf) -> Arc<Self> {
        Arc::new(Self { source, gemini })
    }
    pub fn gemini_home(&self) -> &Path {
        &self.gemini
    }
    async fn deliver(&self) -> Result<()> {
        let credential = self.source.cached().await?;
        ensure!(
            credential.method == "subscription" && credential.kind == antigravity::CREDENTIAL_KIND,
            "antigravity_grant_kind_unsupported"
        );
        let file: antigravity::TokenFile = serde_json::from_str(&credential.secret)
            .map_err(|_| anyhow::anyhow!("antigravity_grant_invalid"))?;
        let contents = Zeroizing::new(file.contents);
        write_token_file(&self.gemini, &file.token_path, &contents)
    }
    fn environment_values(&self) -> ChildEnvironment {
        ChildEnvironment::new(
            "GEMINI_HOME",
            Zeroizing::new(self.gemini.to_string_lossy().into_owned()),
        )
        .and(
            antigravity::DISABLE_AUTO_UPDATE_ENV,
            Zeroizing::new("1".into()),
        )
        .and("BROWSER", Zeroizing::new("/bin/false".into()))
    }
}

#[async_trait]
impl CredentialResolver for AntigravityAuth {
    async fn before_turn(&self) -> std::result::Result<ChildEnvironment, HarnessError> {
        self.source.resume().await.map_err(|_| failure())?;
        self.environment().await
    }
    async fn environment(&self) -> std::result::Result<ChildEnvironment, HarnessError> {
        self.deliver().await.map_err(|_| failure())?;
        Ok(self.environment_values())
    }
}

fn failure() -> HarnessError {
    HarnessError::Protocol(CloudAuthProvider::Antigravity.reconnecting().into())
}

/// Write agy's token file at `relative` (inside `gemini`) unless the file
/// there already holds the same sign-in. Every folder on the way is private
/// and no link is followed; the file is replaced atomically with mode 0600.
pub fn write_token_file(gemini: &Path, relative: &str, contents: &str) -> Result<()> {
    ensure!(
        antigravity::valid_token_path(relative),
        "antigravity_token_path_invalid"
    );
    ensure!(
        !contents.is_empty() && contents.len() <= antigravity::TOKEN_FILE_LIMIT,
        "antigravity_token_invalid"
    );
    let incoming = antigravity::refresh_token(contents).context("antigravity_token_invalid")?;
    let target = gemini.join(relative);
    let mut folder = gemini.to_path_buf();
    private_folder(&folder)?;
    let parent = Path::new(relative)
        .parent()
        .context("antigravity_token_path_invalid")?;
    for part in parent.components() {
        let Component::Normal(name) = part else {
            anyhow::bail!("antigravity_token_path_invalid");
        };
        folder.push(name);
        private_folder(&folder)?;
    }
    match std::fs::symlink_metadata(&target) {
        Ok(existing) => {
            ensure!(existing.is_file(), "antigravity_token_path_invalid");
            let current = Zeroizing::new(std::fs::read_to_string(&target).unwrap_or_default());
            if antigravity::refresh_token(&current).as_deref() == Some(incoming.as_str()) {
                // agy may have refreshed the access token in place; keep it.
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))?;
                return Ok(());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let staging = folder.join(format!(".zuse-token-{}", uuid::Uuid::new_v4().simple()));
    let written = (|| -> Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&staging)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&staging, &target)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    written
}

fn private_folder(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => ensure!(metadata.is_dir(), "antigravity_token_path_invalid"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new().mode(0o700).create(path)?;
        }
        Err(error) => return Err(error.into()),
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const FIRST: &str =
        r#"{"token":{"access_token":"first-access","refresh_token":"first-refresh"}}"#;

    struct Fixture {
        secret: Mutex<String>,
        kind: &'static str,
    }
    #[async_trait]
    impl AntigravityCredentialSource for Fixture {
        async fn cached(&self) -> Result<Credential> {
            Ok(Credential {
                method: "subscription".into(),
                kind: self.kind.into(),
                secret: Zeroizing::new(self.secret.lock().unwrap().clone()),
                expires_at: crate::now_ms() + 900_000,
                account_id: Some("google-subject".into()),
                plan_type: None,
                proxy_base_url: None,
            })
        }
        async fn resume(&self) -> Result<()> {
            Ok(())
        }
    }
    fn grant(contents: &str) -> String {
        serde_json::to_string(&antigravity::TokenFile {
            token_path: antigravity::TOKEN_FILE.into(),
            contents: contents.into(),
        })
        .unwrap()
    }
    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[tokio::test]
    async fn grant_lands_as_agys_private_token_file_and_launch_points_agy_there() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join(".zuse-data");
        let gemini = gemini_home(home.path(), &data).unwrap();
        let auth = AntigravityAuth::new(
            Arc::new(Fixture {
                secret: Mutex::new(grant(FIRST)),
                kind: antigravity::CREDENTIAL_KIND,
            }),
            gemini.clone(),
        );
        let environment = auth.before_turn().await.unwrap();
        let target = home.path().join(antigravity::TOKEN_FILE_IN_HOME);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), FIRST);
        assert_eq!(mode(&target), 0o600);
        assert_eq!(mode(&gemini), 0o700);
        assert_eq!(mode(target.parent().unwrap()), 0o700);
        assert_eq!(
            environment.get("GEMINI_HOME"),
            Some(gemini.to_str().unwrap())
        );
        assert_eq!(
            environment.get(antigravity::DISABLE_AUTO_UPDATE_ENV),
            Some("1")
        );
        assert_eq!(environment.get("BROWSER"), Some("/bin/false"));
        // The token itself is never handed to the agent's environment.
        for key in [
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GOOGLE_OAUTH_ACCESS_TOKEN",
        ] {
            assert_eq!(environment.get(key), None);
        }
        assert!(!target.starts_with(&data));
    }

    #[test]
    fn a_refreshed_file_survives_the_same_grant_and_a_new_sign_in_replaces_it() {
        let gemini = tempfile::tempdir().unwrap();
        write_token_file(gemini.path(), antigravity::TOKEN_FILE, FIRST).unwrap();
        let target = gemini.path().join(antigravity::TOKEN_FILE);
        // agy refreshed the access token and rewrote its file.
        let refreshed =
            r#"{"token":{"access_token":"refreshed-access","refresh_token":"first-refresh"}}"#;
        std::fs::write(&target, refreshed).unwrap();
        write_token_file(gemini.path(), antigravity::TOKEN_FILE, FIRST).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), refreshed);
        // The user signed in again: a new refresh token replaces the file.
        let second =
            r#"{"token":{"access_token":"second-access","refresh_token":"second-refresh"}}"#;
        write_token_file(gemini.path(), antigravity::TOKEN_FILE, second).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), second);
        assert_eq!(mode(&target), 0o600);
        // No staging file is left behind.
        assert_eq!(
            std::fs::read_dir(target.parent().unwrap()).unwrap().count(),
            1
        );
    }

    #[test]
    fn token_paths_never_escape_or_follow_links() {
        let root = tempfile::tempdir().unwrap();
        let gemini = root.path().join(".gemini");
        for path in [
            "../.ssh/authorized_keys",
            "/etc/passwd",
            "antigravity-cli/../../x",
        ] {
            assert!(write_token_file(&gemini, path, FIRST).is_err(), "{path}");
        }
        // A link planted where agy's folder belongs is refused, not followed.
        std::fs::create_dir(&gemini).unwrap();
        let elsewhere = root.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, gemini.join(antigravity::APP_DATA_DIR)).unwrap();
        assert!(write_token_file(&gemini, antigravity::TOKEN_FILE, FIRST).is_err());
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
        assert!(write_token_file(&gemini, antigravity::TOKEN_FILE, r#"{"token":{}}"#).is_err());
    }

    #[test]
    fn the_login_never_lives_under_the_backed_up_data_folder() {
        let home = Path::new("/home/zuse");
        assert!(gemini_home(home, Path::new("/home/zuse/.zuse-data")).is_ok());
        assert!(gemini_home(home, Path::new("/home/zuse/.gemini/data")).is_err());
        assert!(gemini_home(home, Path::new("/home")).is_err());
        assert!(gemini_home(Path::new("relative"), Path::new("/data")).is_err());
    }

    #[tokio::test]
    async fn another_grant_kind_never_writes_a_file() {
        let home = tempfile::tempdir().unwrap();
        let auth = AntigravityAuth::new(
            Arc::new(Fixture {
                secret: Mutex::new("bare-access-token".into()),
                kind: "oauth-token",
            }),
            home.path().join(".gemini"),
        );
        let Err(error) = auth.environment().await else {
            panic!("another grant kind was accepted");
        };
        assert!(
            matches!(error, HarnessError::Protocol(code) if code == "antigravity-auth-reconnecting")
        );
        assert!(!home.path().join(".gemini").exists());
    }
}
