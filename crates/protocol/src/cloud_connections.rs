//! Public agent-connection metadata. Credential input must never derive Debug.
use super::cloud_computers::AgentId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectionScope {
    Personal,
    Workspace,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_scope: Option<ConnectionScope>,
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

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigureConnection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_scope: Option<ConnectionScope>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_scope: Option<ConnectionScope>,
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
        assert!(AgentId::Antigravity.personal_only());
        assert!(!AgentId::Grok.personal_only());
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
