//! Which copy of an account's tokens is current, and who renews them.
//!
//! One account can be signed in at three places on this computer: its saved
//! slot, the CLI's live login, and the private CLI home its chats run in
//! (see [`selection`]). A Claude login's refresh token works once, so the
//! first place to renew leaves the others holding dead tokens. Usage checks,
//! account switches and chats therefore start from the newest copy, and
//! tokens a CLI runs on are renewed only by that CLI, under its own lock.
//! Zuse itself renews just the slots no CLI is using.

use zuse_providers::ClaudeHarness;

use super::*;

/// How often a login is read again while its CLI renews it. On macOS that
/// starts `security` twice.
const RENEWAL_POLL: Duration = Duration::from_millis(500);

/// How long a check waits for that: chats can't start on an account meanwhile
/// ([`Inner::ops`]). It usually takes a second or two.
const RENEWAL_WAIT: Duration = Duration::from_secs(10);

/// Who runs on an account's tokens, and so renews them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TokenOwner {
    /// Nobody but zuse: the saved slot.
    Zuse,
    /// The CLI's live login.
    LiveLogin,
    /// The CLI home this account's chats run in.
    ChatHome(PathBuf),
}

/// The newest copy of an account's credentials.
#[derive(Debug, Clone)]
pub(super) struct CurrentLogin {
    pub credentials: serde_json::Value,
    pub owner: TokenOwner,
}

impl CurrentLogin {
    pub(super) fn cli_owned(&self) -> bool {
        self.owner != TokenOwner::Zuse
    }
}

impl AgentAccounts {
    /// The private CLI home chats that pick `account_id` run in.
    pub(super) fn chat_home(&self, harness: HarnessId, account_id: &str) -> PathBuf {
        self.inner
            .config
            .root_dir()
            .join("chat-homes")
            .join(harness_slug(harness))
            .join(account_id)
    }

    /// The newest credentials of `slot`'s account. `active`: it is also the
    /// CLI's live login.
    pub(super) async fn current_login(
        &self,
        harness: HarnessId,
        slot: &Slot,
        active: bool,
    ) -> CurrentLogin {
        let live = match harness {
            // The slot is a copy of it, unless the CLI had to sign it out.
            HarnessId::ClaudeCode if active => {
                self.read_claude_credentials_cached(&slot.account_key)
                    .await
                    .0
            }
            _ => None,
        };
        let saved = CurrentLogin {
            credentials: live.unwrap_or_else(|| slot.credentials.clone()),
            owner: match active {
                true => TokenOwner::LiveLogin,
                false => TokenOwner::Zuse,
            },
        };
        let Some(credentials) = self.chat_home_credentials(harness, slot).await else {
            return saved;
        };
        let newer = match (
            renewed_at(harness, &credentials),
            renewed_at(harness, &saved.credentials),
        ) {
            // Even means both hold the same tokens. The live login's CLI
            // looks after them, or else the chats' own.
            (Some(chat), Some(saved)) if active => chat > saved,
            (Some(chat), Some(saved)) => chat >= saved,
            (chat, _) => chat.is_some(),
        };
        match newer {
            true => CurrentLogin {
                credentials,
                owner: TokenOwner::ChatHome(self.chat_home(harness, &slot.id)),
            },
            false => saved,
        }
    }

    /// What to sign the account's chat home in with, now that the saved login
    /// has changed: that one, unless it has no tokens or chats renewed theirs
    /// since. It can change without a new sign-in, to tokens theirs replaced.
    pub(super) async fn chat_home_login(
        &self,
        harness: HarnessId,
        slot: &Slot,
    ) -> serde_json::Value {
        let saved_at = renewed_at(harness, &slot.credentials);
        match self.chat_home_credentials(harness, slot).await {
            Some(chats)
                if claude_signed_out(&slot.credentials)
                    || (saved_at.is_some() && renewed_at(harness, &chats) > saved_at) =>
            {
                chats
            }
            _ => slot.credentials.clone(),
        }
    }

    /// What the account's chat home is signed in with, if it still is that
    /// account: `/login` inside a chat can leave another one there.
    async fn chat_home_credentials(
        &self,
        harness: HarnessId,
        slot: &Slot,
    ) -> Option<serde_json::Value> {
        let home = self.chat_home(harness, &slot.id);
        match harness {
            HarnessId::ClaudeCode => {
                let config = read_json(&home.join(".claude.json"))?;
                let account = claude_account_key(config.get("oauthAccount")?)?;
                let credentials = self.read_chat_home_claude(&home).await?;
                (account == slot.account_key && claude_access_token(&credentials).is_ok())
                    .then_some(credentials)
            }
            HarnessId::Codex => {
                let credentials = read_json(&home.join("auth.json"))?;
                let account = parse_codex_auth(credentials.clone())?.account_key;
                (account == slot.account_key).then_some(credentials)
            }
            _ => None,
        }
    }

    /// The Claude login in a chat home, where the CLI reads it (see
    /// [`Self::read_claude_credentials`]).
    async fn read_chat_home_claude(&self, home: &Path) -> Option<serde_json::Value> {
        #[cfg(target_os = "macos")]
        if self.inner.config.claude_keychain_service.is_some()
            && let (Some(credentials), _) =
                keychain::read_credentials(&claude_keychain_service(Some(home))).await
        {
            return Some(credentials);
        }
        read_json(&home.join(".credentials.json"))
    }

    /// Sign a chat home in with `credentials`, where its CLI reads them.
    pub(super) async fn write_chat_home_credentials(
        &self,
        harness: HarnessId,
        home: &Path,
        credentials: &serde_json::Value,
    ) -> Result<(), EngineError> {
        let json = credentials.to_string();
        #[cfg(target_os = "macos")]
        if harness == HarnessId::ClaudeCode && self.inner.config.claude_keychain_service.is_some() {
            let service = claude_keychain_service(Some(home));
            if keychain::has_item(&service).await {
                keychain::write_credentials(&service, &json).await?;
            }
        }
        let file = match harness {
            HarnessId::ClaudeCode => ".credentials.json",
            _ => "auth.json",
        };
        write_file_atomic(&home.join(file), json.as_bytes(), true)
    }

    /// Put newer tokens in `login`, from whoever renews them. `false`: there
    /// are none to be had right now.
    pub(super) async fn renew_claude(
        &self,
        slot: &Slot,
        login: &mut CurrentLogin,
    ) -> Result<bool, ProbeError> {
        if !self.inner.endpoints.allow_slot_refresh {
            return Ok(false);
        }
        let renewed = match login.cli_owned() {
            true => self.renew_with_cli(slot, login).await,
            false => self.refresh_claude_slot(slot).await?,
        };
        let Some(renewed) = renewed else {
            return Ok(false);
        };
        if login.owner == TokenOwner::LiveLogin && claude_access_token(&renewed).is_ok() {
            self.share_renewed_live_login(slot, &login.credentials, &renewed)
                .await;
        }
        login.credentials = renewed;
        Ok(true)
    }

    /// Have Claude Code renew the login it runs on. Returns what it stored:
    /// new tokens, or none when the provider has ended the login.
    async fn renew_with_cli(&self, slot: &Slot, login: &CurrentLogin) -> Option<serde_json::Value> {
        // It would leave any other login as it is.
        if !self.inner.config.renew_claude_with_cli || !claude_renewable(&login.credentials) {
            return None;
        }
        let claude = match lock(&self.inner.cli_overrides).get(&HarnessId::ClaudeCode) {
            Some(path) => ClaudeHarness::new().with_executable(path.clone()),
            None => ClaudeHarness::new(),
        };
        let home = match &login.owner {
            TokenOwner::ChatHome(home) => Some(home.clone()),
            _ => None,
        };
        let (accounts, id) = (self.clone(), slot.id.clone());
        // Carries on when nobody waits any more: the next check finds the
        // new tokens.
        let renewal = tokio::spawn(async move {
            let in_flight = &accounts.inner.inflight_refreshes;
            if !lock(in_flight).insert(id.clone()) {
                return None;
            }
            let _release = InflightGuard {
                set: in_flight,
                keys: vec![id.clone()],
            };
            let stored = async {
                loop {
                    tokio::time::sleep(RENEWAL_POLL).await;
                    let stored = match &home {
                        Some(home) => accounts.read_chat_home_claude(home).await,
                        None => accounts.read_claude_credentials().await.0,
                    };
                    if let Some(stored) = stored
                        && !claude_renewable(&stored)
                    {
                        return stored;
                    }
                }
            };
            let renewed = claude.renew_login(home.as_deref(), stored).await;
            *lock(&accounts.inner.claude_credentials) = None;
            renewed
                .inspect_err(|error| {
                    tracing::warn!(slot = %id, %error, "a Claude login was not renewed");
                })
                .ok()
        });
        let renewed = tokio::time::timeout(RENEWAL_WAIT, renewal).await.ok()?;
        if login.owner == TokenOwner::LiveLogin {
            // Another account may have signed in meanwhile.
            let account = self.live_account_key(HarnessId::ClaudeCode, None).await;
            if account.as_deref() != Some(slot.account_key.as_str()) {
                return None;
            }
        }
        renewed.ok()?
    }

    /// The slot, and a chat home that was signed in from it, held the same
    /// tokens as the live login, which renewing has used up. Pass the new
    /// ones on, so chats on this account aren't signed out.
    async fn share_renewed_live_login(
        &self,
        slot: &Slot,
        used: &serde_json::Value,
        renewed: &serde_json::Value,
    ) {
        let saved = self.write_slot(&Slot {
            credentials: renewed.clone(),
            saved_at: now_ms(),
            ..slot.clone()
        });
        let home = self.chat_home(HarnessId::ClaudeCode, &slot.id);
        let shared = match self.read_chat_home_claude(&home).await {
            Some(chat)
                if claude_refresh_token(&chat).is_some()
                    && claude_refresh_token(&chat) == claude_refresh_token(used) =>
            {
                let tokens = renewed.get("claudeAiOauth").cloned().unwrap_or_default();
                self.write_chat_home_credentials(
                    HarnessId::ClaudeCode,
                    &home,
                    &with_claude_ai_oauth(&chat, tokens),
                )
                .await
            }
            _ => Ok(()),
        };
        if let Err(error) = saved.and(shared) {
            tracing::warn!(slot = %slot.id, %error, "a renewed Claude login was not shared");
        }
    }
}

/// The account key of a `.claude.json` identity.
pub(super) fn claude_account_key(oauth_account: &serde_json::Value) -> Option<String> {
    str_field(oauth_account, "accountUuid").or_else(|| str_field(oauth_account, "emailAddress"))
}

/// Whether the CLI has cleared this login's tokens: it does when they can no
/// longer be renewed.
pub(super) fn claude_signed_out(credentials: &serde_json::Value) -> bool {
    credentials
        .get("claudeAiOauth")
        .is_some_and(|oauth| str_field(oauth, "accessToken").is_none())
}

pub(super) fn claude_access_token(credentials: &serde_json::Value) -> Result<String, ProbeError> {
    let none = |why| ProbeError::NoCredentials { why };
    let oauth = credentials
        .get("claudeAiOauth")
        .ok_or(none(NoCredentials::Missing))?;
    str_field(oauth, "accessToken").ok_or(none(NoCredentials::SignedOut))
}

fn claude_refresh_token(credentials: &serde_json::Value) -> Option<String> {
    str_field(credentials.get("claudeAiOauth")?, "refreshToken")
}

/// Whether Claude Code renews this login when it starts: it has expired, and
/// wasn't ended by the provider, for which the CLI drops the refresh token.
fn claude_renewable(credentials: &serde_json::Value) -> bool {
    let expires_at = credentials
        .get("claudeAiOauth")
        .and_then(|oauth| oauth.get("expiresAt")?.as_i64());
    claude_refresh_token(credentials).is_some() && expires_at.is_some_and(|at| at <= now_ms())
}

/// `None` when the login doesn't say: the CLI has written 0 for good tokens.
fn claude_expires_at(credentials: &serde_json::Value) -> Option<i64> {
    credentials
        .get("claudeAiOauth")?
        .get("expiresAt")?
        .as_i64()
        .filter(|at| *at > 0)
}

/// Puts two copies of one account's tokens in order: later is newer. Claude's
/// only say when they expire, which moves with every renewal.
fn renewed_at(harness: HarnessId, credentials: &serde_json::Value) -> Option<i64> {
    match harness {
        HarnessId::ClaudeCode => claude_expires_at(credentials),
        _ => parse_when(credentials.get("last_refresh")).map(|at| at.timestamp_millis()),
    }
}
