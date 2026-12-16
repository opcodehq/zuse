//! Public agent-connection metadata. Credential input must never derive Debug.
use super::cloud_computers::AgentId;
use serde::{Deserialize, Serialize};

/// Who a cloud agent connection belongs to inside the current workspace.
///
/// The wire values keep the names older apps read and send (`personal`,
/// `workspace`), so a desktop from before member connections still works.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionOwner {
    /// The member's own connection in this workspace (a subscription, a
    /// sign-in or their own key). Only their own chats use it.
    #[serde(rename = "personal")]
    Member,
    /// Set up by the workspace's admins for every member (API keys).
    #[serde(rename = "workspace")]
    Shared,
}
impl ConnectionOwner {
    /// What a row shows for its owner.
    pub fn label(self) -> &'static str {
        match self {
            Self::Member => "You",
            Self::Shared => "Shared with workspace",
        }
    }
    /// The owner a new connection gets when the request names none: API keys
    /// are shared, every subscription or sign-in is the member's own.
    pub fn default_for(method: ConnectionMethod) -> Self {
        if method == ConnectionMethod::ApiKey {
            Self::Shared
        } else {
            Self::Member
        }
    }
    /// Only API keys can be shared with a workspace. A subscription or
    /// sign-in always belongs to the member who connected it.
    pub fn allows(self, method: ConnectionMethod) -> bool {
        self == Self::Member || method == ConnectionMethod::ApiKey
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConnectionMethod {
    ApiKey,
    SetupToken,
    DeviceCode,
    /// Sign in with Google: the app opens Google's page, the user pastes the
    /// code it shows ([`SubmitLoginCode`]).
    GoogleSignIn,
}
impl ConnectionMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApiKey => "api-key",
            Self::SetupToken => "setup-token",
            Self::DeviceCode => "device-code",
            Self::GoogleSignIn => "google-sign-in",
        }
    }
    /// The interactive sign-in an agent's login starts with, if it has one.
    pub fn login_for(agent: AgentId) -> Option<Self> {
        match agent {
            AgentId::Codex | AgentId::Grok => Some(Self::DeviceCode),
            AgentId::Antigravity => Some(Self::GoogleSignIn),
            AgentId::Claude => None,
        }
    }
    /// Started with [`StartConnectionLogin`], never configured with a secret.
    pub fn interactive(self) -> bool {
        matches!(self, Self::DeviceCode | Self::GoogleSignIn)
    }
    /// Remove terminal wrapping from Claude setup tokens before submission or storage.
    pub fn normalize_secret(self, agent: AgentId, secret: &str) -> String {
        if agent == AgentId::Claude && self == Self::SetupToken {
            secret.chars().filter(|c| !c.is_whitespace()).collect()
        } else {
            secret.trim().to_owned()
        }
    }

    pub fn supported(self, agent: AgentId) -> bool {
        match self {
            Self::ApiKey => agent != AgentId::Antigravity,
            Self::SetupToken => agent == AgentId::Claude,
            Self::DeviceCode => matches!(agent, AgentId::Codex | AgentId::Grok),
            Self::GoogleSignIn => agent == AgentId::Antigravity,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConnectionState {
    Pending,
    Connected,
    ReconnectRequired,
    Revoked,
    Error,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConnection {
    #[serde(
        default,
        rename = "ownerScope",
        skip_serializing_if = "Option::is_none"
    )]
    pub owner: Option<ConnectionOwner>,
    pub connection_id: String,
    pub agent: AgentId,
    pub method: ConnectionMethod,
    pub state: ConnectionState,
    pub account_label: Option<String>,
    pub expires_at: Option<i64>,
    pub version: i64,
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_update: Option<LoginOperation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_update_key: Option<String>,
}

impl AgentConnection {
    /// A sign-in that ended without ever producing a working account: it
    /// is not an account. Every successful sign-in moves a row past its
    /// first version, so a row still at version 1 in `Error` never
    /// connected (an abandoned, cancelled or rejected first sign-in). A
    /// row that connected once and later broke keeps showing as an account
    /// that needs a reconnect.
    pub fn failed_sign_in(&self) -> bool {
        self.version == 1 && self.state == ConnectionState::Error
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigureConnection {
    #[serde(
        default,
        rename = "connectionScope",
        skip_serializing_if = "Option::is_none"
    )]
    pub owner: Option<ConnectionOwner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    pub agent: AgentId,
    pub method: ConnectionMethod,
    pub secret: String,
    pub idempotency_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartConnectionLogin {
    #[serde(
        default,
        rename = "connectionScope",
        skip_serializing_if = "Option::is_none"
    )]
    pub owner: Option<ConnectionOwner>,
    pub agent: AgentId,
    pub connection_id: Option<String>,
    pub idempotency_key: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoginState {
    Queued,
    Authorizing,
    Connected,
    Expired,
    Cancelled,
    Error,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginOperation {
    pub operation_id: String,
    pub connection_id: String,
    pub agent: AgentId,
    pub state: LoginState,
    pub verification_url: Option<String>,
    pub verification_code: Option<String>,
    pub expires_at: i64,
    pub error_code: Option<String>,
    /// The sign-in waits for the code Google's page showed
    /// ([`SubmitLoginCode`]). False once a code was sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaiting_code: bool,
}

/// The authorization code a Google sign-in page showed, pasted by the user.
/// Also accepts the full URL of the page. Never derives Debug.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmitLoginCode {
    pub code: String,
}
impl SubmitLoginCode {
    /// Longest code or callback URL accepted.
    pub const LIMIT: usize = 4096;
    /// The trimmed code, or `None` when it cannot be a code or callback URL.
    pub fn normalized(&self) -> Option<&str> {
        let code = self.code.trim();
        (!code.is_empty()
            && code.len() <= Self::LIMIT
            && code.bytes().all(|b| b.is_ascii_graphic()))
        .then_some(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn google_sign_in_is_antigravity_only_and_interactive() {
        assert!(ConnectionMethod::GoogleSignIn.supported(AgentId::Antigravity));
        assert!(!ConnectionMethod::GoogleSignIn.supported(AgentId::Codex));
        assert!(!ConnectionMethod::ApiKey.supported(AgentId::Antigravity));
        assert!(!ConnectionMethod::DeviceCode.supported(AgentId::Antigravity));
        assert_eq!(
            ConnectionMethod::login_for(AgentId::Antigravity),
            Some(ConnectionMethod::GoogleSignIn)
        );
        assert!(ConnectionMethod::GoogleSignIn.interactive());
        assert_eq!(
            serde_json::to_value(ConnectionMethod::GoogleSignIn).unwrap(),
            "google-sign-in"
        );
        assert!(AgentId::Antigravity.member_only());
        assert!(!AgentId::Grok.member_only());
    }

    #[test]
    fn owners_keep_the_wire_names_older_apps_use() {
        assert_eq!(
            serde_json::to_value(ConnectionOwner::Member).unwrap(),
            "personal"
        );
        assert_eq!(
            serde_json::to_value(ConnectionOwner::Shared).unwrap(),
            "workspace"
        );
        let old: StartConnectionLogin = serde_json::from_value(serde_json::json!({
            "connectionScope":"personal","agent":"claude","connectionId":null,"idempotencyKey":"k"
        }))
        .unwrap();
        assert_eq!(old.owner, Some(ConnectionOwner::Member));
        let old: AgentConnection = serde_json::from_value(serde_json::json!({
            "ownerScope":"workspace","connectionId":"c","agent":"codex","method":"api-key",
            "state":"connected","accountLabel":null,"expiresAt":null,"version":1,"errorCode":null
        }))
        .unwrap();
        assert_eq!(old.owner, Some(ConnectionOwner::Shared));
        assert_eq!(
            serde_json::to_value(&old).unwrap()["ownerScope"],
            "workspace"
        );
    }

    #[test]
    fn rows_read_you_or_shared_and_only_keys_are_shared() {
        assert_eq!(ConnectionOwner::Member.label(), "You");
        assert_eq!(ConnectionOwner::Shared.label(), "Shared with workspace");
        assert_eq!(
            ConnectionOwner::default_for(ConnectionMethod::ApiKey),
            ConnectionOwner::Shared
        );
        for method in [
            ConnectionMethod::SetupToken,
            ConnectionMethod::DeviceCode,
            ConnectionMethod::GoogleSignIn,
        ] {
            assert_eq!(
                ConnectionOwner::default_for(method),
                ConnectionOwner::Member
            );
            assert!(!ConnectionOwner::Shared.allows(method));
            assert!(ConnectionOwner::Member.allows(method));
        }
        assert!(ConnectionOwner::Shared.allows(ConnectionMethod::ApiKey));
        assert!(ConnectionOwner::Member.allows(ConnectionMethod::ApiKey));
    }

    #[test]
    fn pasted_codes_are_trimmed_and_bounded() {
        let code = |c: &str| SubmitLoginCode { code: c.into() };
        assert_eq!(code("  4/0Ab-x_y \n").normalized(), Some("4/0Ab-x_y"));
        assert_eq!(code("").normalized(), None);
        assert_eq!(code("two words").normalized(), None);
        assert_eq!(code(&"a".repeat(5000)).normalized(), None);
        assert!(
            serde_json::from_value::<SubmitLoginCode>(
                serde_json::json!({"code":"x","ownerId":"other"})
            )
            .is_err()
        );
    }

    #[test]
    fn secret_input_refuses_unexpected_unowned_fields() {
        assert!(serde_json::from_value::<ConfigureConnection>(serde_json::json!({"agent":"codex","method":"api-key","secret":"value","ownerId":"other-account"})).is_err());
    }
}
