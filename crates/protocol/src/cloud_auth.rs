//! Existing account-authority grant contracts. Ciphertext is opaque to the API.
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// How long one credential refresh may take, and so how long everything that
/// can be waiting on one must wait. The server's refresh bound is the source;
/// every wait on a computer is derived from it, so a caller never gives up on
/// a refresh that is still allowed to finish.
pub mod refresh_timing {
    use super::Duration;

    /// The refresh driver's own limit for one provider refresh.
    pub const DRIVER_SECONDS: u64 = 15;
    /// Extra time the server gives the driver to report and exit.
    pub const DRIVER_GRACE_SECONDS: u64 = 5;
    /// Longest a server-side refresh runs before it reaches an outcome.
    pub const REFRESH_BOUND: Duration = Duration::from_secs(DRIVER_SECONDS + DRIVER_GRACE_SECONDS);
    /// One provider grant request: a full refresh plus the round trip, the
    /// wait for another caller's refresh and the journal writes.
    pub const GRANT_REQUEST: Duration = REFRESH_BOUND.saturating_add(Duration::from_secs(15));
    /// A computer-side wait for a credential that may need a grant (an auth
    /// bridge answering its CLI, a pre-turn check): one grant request plus a
    /// margin, so the grant fails or succeeds before the wait ends.
    pub const CREDENTIAL_WAIT: Duration = GRANT_REQUEST.saturating_add(Duration::from_secs(5));
    /// A helper process asking a bridge: the bridge's wait plus a margin, so
    /// the helper always receives the bridge's answer.
    pub const HELPER_WAIT: Duration = CREDENTIAL_WAIT.saturating_add(Duration::from_secs(2));

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn every_wait_covers_the_one_before_it() {
            assert_eq!(REFRESH_BOUND, Duration::from_secs(20));
            assert!(GRANT_REQUEST > REFRESH_BOUND);
            assert!(CREDENTIAL_WAIT > GRANT_REQUEST);
            assert!(HELPER_WAIT > CREDENTIAL_WAIT);
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloudAuthProvider {
    Claude,
    Codex,
    Cursor,
    Grok,
    Antigravity,
}
impl CloudAuthProvider {
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::Grok => "grok",
            Self::Antigravity => "antigravity",
        }
    }
    pub fn reconnecting(self) -> &'static str {
        match self {
            Self::Claude => "claude-auth-reconnecting",
            Self::Codex => "codex-auth-reconnecting",
            Self::Cursor => "cursor-auth-reconnecting",
            Self::Grok => "grok-auth-reconnecting",
            Self::Antigravity => "antigravity-auth-reconnecting",
        }
    }
    pub fn reconnect_required(self) -> &'static str {
        match self {
            Self::Claude => "claude-auth-reconnect-required",
            Self::Codex => "codex-auth-reconnect-required",
            Self::Cursor => "cursor-auth-reconnect-required",
            Self::Grok => "grok-auth-reconnect-required",
            Self::Antigravity => "antigravity-auth-reconnect-required",
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GrantReason {
    Initial,
    Proactive,
    Unauthorized,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderGrantRequest {
    pub request_id: String,
    pub protocol_version: u32,
    pub runtime_generation: i64,
    pub credential_public_jwk: String,
    pub reason: GrantReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_provider_account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_chatgpt_account_id: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SealedProviderGrant {
    pub protocol_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<CloudAuthProvider>,
    pub request_id: String,
    pub key_thumbprint: String,
    pub authority_incarnation_id: String,
    pub authority_epoch: i64,
    pub wrapped_key: String,
    pub iv: String,
    pub ciphertext: String,
    pub tag: String,
}
impl SealedProviderGrant {
    /// Field order is the original JSON.stringify order, including the optional Codex discriminator.
    pub fn additional_data(&self) -> Vec<u8> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Aad<'a> {
            protocol_version: u32,
            #[serde(skip_serializing_if = "Option::is_none")]
            provider_id: Option<CloudAuthProvider>,
            request_id: &'a str,
            key_thumbprint: &'a str,
            authority_incarnation_id: &'a str,
            authority_epoch: i64,
        }
        serde_json::to_vec(&Aad {
            protocol_version: self.protocol_version,
            provider_id: self.provider_id,
            request_id: &self.request_id,
            key_thumbprint: &self.key_thumbprint,
            authority_incarnation_id: &self.authority_incarnation_id,
            authority_epoch: self.authority_epoch,
        })
        .expect("grant metadata serializes")
    }
}

/// Where Google's `agy` CLI keeps its sign-in, and how a sealed grant carries
/// it to a cloud machine. The one place that names the token file: the
/// server's sign-in driver, the machine runtime, backups and image scrubbing
/// all read it from here.
///
/// The path is what agy 1.5.27 is expected to write after `agy acp --login`
/// in its default app data folder (`antigravity-cli`). It still needs to be
/// confirmed against a real Google sign-in; the sign-in driver also finds the
/// file if agy writes it elsewhere inside that folder.
pub mod antigravity {
    use serde::{Deserialize, Serialize};

    /// agy's data folder under the home directory (`GEMINI_HOME`).
    pub const GEMINI_DIR: &str = ".gemini";
    /// agy's default app data folder, inside [`GEMINI_DIR`].
    pub const APP_DATA_DIR: &str = "antigravity-cli";
    /// The token file, relative to `GEMINI_HOME`.
    pub const TOKEN_FILE: &str = "antigravity-cli/antigravity-oauth-token";
    /// The token file, relative to the home directory.
    pub const TOKEN_FILE_IN_HOME: &str = ".gemini/antigravity-cli/antigravity-oauth-token";
    /// Largest token file accepted anywhere.
    pub const TOKEN_FILE_LIMIT: usize = 16 * 1024;
    /// The grant's `credentialKind` for a whole token file.
    pub const CREDENTIAL_KIND: &str = "token-file";
    /// agy updates itself unless told not to; cloud machines update agy
    /// through harness bundles instead.
    pub const DISABLE_AUTO_UPDATE_ENV: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";

    /// The secret inside a sealed Antigravity grant: agy's own token file,
    /// opened only on the user's machine and written where agy reads it.
    /// Never derives Debug.
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct TokenFile {
        /// Relative to `GEMINI_HOME`; see [`valid_token_path`].
        pub token_path: String,
        /// The file's exact contents as agy wrote them.
        pub contents: String,
    }

    /// A token path is a plain relative path inside agy's app data folder:
    /// no parent steps, no absolute paths, no hidden escapes.
    pub fn valid_token_path(path: &str) -> bool {
        let parts: Vec<&str> = path.split('/').collect();
        path.len() <= 200
            && parts.len() >= 2
            && parts[0] == APP_DATA_DIR
            && parts.iter().all(|part| {
                !part.is_empty()
                    && *part != "."
                    && *part != ".."
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
    }

    /// The refresh token inside agy's token file, if it has one. Machines use
    /// it to tell a new sign-in from the file agy already refreshed.
    pub fn refresh_token(contents: &str) -> Option<String> {
        let value: serde_json::Value = serde_json::from_str(contents).ok()?;
        let token = value.get("token").unwrap_or(&value);
        token["refresh_token"]
            .as_str()
            .or_else(|| token["refreshToken"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn token_paths_stay_inside_the_app_data_folder() {
            assert!(valid_token_path(TOKEN_FILE));
            assert_eq!(TOKEN_FILE_IN_HOME, format!("{GEMINI_DIR}/{TOKEN_FILE}"));
            for path in [
                "",
                "antigravity-oauth-token",
                "/etc/passwd",
                "antigravity-cli/../../.ssh/id_rsa",
                "antigravity-cli//token",
                "antigravity-cli/./token",
                "other/token",
                "antigravity-cli/to ken",
            ] {
                assert!(!valid_token_path(path), "{path}");
            }
        }

        #[test]
        fn refresh_token_reads_the_wrapped_and_flat_shapes() {
            assert_eq!(
                refresh_token(r#"{"token":{"access_token":"a","refresh_token":"r"}}"#).as_deref(),
                Some("r")
            );
            assert_eq!(
                refresh_token(r#"{"refresh_token":"flat"}"#).as_deref(),
                Some("flat")
            );
            assert_eq!(refresh_token(r#"{"token":{"access_token":"a"}}"#), None);
            assert_eq!(refresh_token("not json"), None);
        }
    }
}
