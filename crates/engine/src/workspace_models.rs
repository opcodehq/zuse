//! Native use of account/workspace API keys through the existing server authority.
//! Only metadata and the caller's short-lived Zuse credential reach this device.
use crate::{account::Account, harness_models::HarnessModel};
use futures::StreamExt;
use serde::Deserialize;
use std::time::Duration;
use zuse_harness::{
    Error,
    transport::{Authentication, Capabilities, Credential, Protocol, Route},
};

#[derive(Clone)]
pub(crate) struct WorkspaceModels {
    account: Account,
    user: String,
    organization: String,
    origin: String,
    http: reqwest::Client,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Inventory {
    workspace_id: String,
    user_id: String,
    connections: Vec<Connection>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    #[serde(default)]
    authority_epoch: i64,
    id: String,
    provider: String,
    protocol: Protocol,
    models: Vec<HarnessModel>,
}
impl WorkspaceModels {
    pub fn new(account: Account) -> Option<Self> {
        let organization = account.selected_workspace()?;
        let user = account.status().user?.id;
        let origin = crate::api_origins::from_env().cloud;
        let url = reqwest::Url::parse(&origin).ok()?;
        if (url.scheme() != "https"
            && !(url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "::1"))))
            || url.path() != "/"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .ok()?;
        Some(Self {
            account,
            user,
            organization,
            origin,
            http,
        })
    }
    fn current(&self) -> Result<(), Error> {
        if self.account.status().user.as_ref().map(|u| u.id.as_str()) != Some(&self.user)
            || self.account.selected_workspace().as_deref() != Some(&self.organization)
        {
            return Err(Error::Interrupted);
        }
        Ok(())
    }
    pub(crate) async fn policy(&self) -> Result<serde_json::Value, Error> {
        self.current()?;
        let token = self
            .account
            .credential()
            .await
            .map_err(|_| Error::AccountsUnavailable)?;
        if token.subject != self.user {
            return Err(Error::Interrupted);
        }
        let response = self
            .http
            .get(format!(
                "{}/v1/workspace/model-policy",
                self.origin.trim_end_matches('/')
            ))
            .header(
                "x-zuse-workspace",
                format!("organization:{}", self.organization),
            )
            .bearer_auth(token.access_token)
            .send()
            .await
            .map_err(|_| Error::AccountsUnavailable)?;
        if !response.status().is_success() {
            return Err(Error::AccountsUnavailable);
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| Error::AccountsUnavailable)?;
            if bytes.len() + chunk.len() > 65536 {
                return Err(Error::AccountsUnavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        let policy = serde_json::from_slice(&bytes).map_err(|_| Error::AccountsUnavailable)?;
        self.current()?;
        Ok(policy)
    }
    pub(crate) fn policy_allows(
        policy: &serde_json::Value,
        model: &str,
        personal_key: bool,
    ) -> bool {
        if personal_key && policy["allowPersonalKeys"] == false {
            return false;
        }
        let raw = model
            .splitn(3, '/')
            .nth(2)
            .unwrap_or_else(|| model.split_once('/').map(|(_, m)| m).unwrap_or(model));
        policy["allowedModels"]
            .as_array()
            .is_none_or(|models| models.is_empty() || models.iter().any(|m| m == model || m == raw))
    }
    async fn inventory(&self) -> Result<Inventory, Error> {
        self.current()?;
        let token = self
            .account
            .credential()
            .await
            .map_err(|_| Error::AccountsUnavailable)?;
        if token.subject != self.user {
            return Err(Error::Interrupted);
        }
        let response = self
            .http
            .get(format!(
                "{}/v1/workspaces/{}/model-connections",
                self.origin.trim_end_matches('/'),
                self.organization
            ))
            .bearer_auth(token.access_token)
            .send()
            .await
            .map_err(|_| Error::AccountsUnavailable)?;
        if !response.status().is_success() {
            return Err(Error::AccountsUnavailable);
        }
        let mut data = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| Error::AccountsUnavailable)?;
            if data.len() + chunk.len() > 2 * 1024 * 1024 {
                return Err(Error::AccountsUnavailable);
            }
            data.extend_from_slice(&chunk);
        }
        let result: Inventory =
            serde_json::from_slice(&data).map_err(|_| Error::AccountsUnavailable)?;
        self.current()?;
        if result.user_id != self.user
            || result.workspace_id != self.organization
            || result.connections.len() > 32
        {
            return Err(Error::AccountsUnavailable);
        }
        Ok(result)
    }
    pub async fn models(&self) -> Result<Vec<HarnessModel>, Error> {
        let mut models = Vec::new();
        for connection in self.inventory().await?.connections {
            if !supported(&connection) {
                continue;
            }
            for mut model in connection.models.into_iter().take(2048) {
                if valid_id(&model.id) {
                    model.id = format!("workspace/{}/{}", connection.provider, model.id);
                    models.push(model)
                }
            }
        }
        Ok(models)
    }
    pub async fn credential(&self, model: &str, chat: &str) -> Result<(String, Credential), Error> {
        let parts: Vec<_> = model.splitn(3, '/').collect();
        if parts.len() != 3 || parts[0] != "workspace" || !valid_id(parts[2]) {
            return Err(Error::AccountsUnavailable);
        }
        let connection = self
            .inventory()
            .await?
            .connections
            .into_iter()
            .find(|c| {
                c.provider == parts[1] && supported(c) && c.models.iter().any(|m| m.id == parts[2])
            })
            .ok_or(Error::AccountsUnavailable)?;
        let op = match connection.protocol {
            Protocol::Messages => "messages",
            Protocol::Responses => "responses",
            Protocol::ChatCompletions => "chat-completions",
            _ => return Err(Error::AccountsUnavailable),
        };
        let mut endpoint = reqwest::Url::parse(&format!(
            "{}/v1/workspaces/{}/models/{}/{op}",
            self.origin.trim_end_matches('/'),
            self.organization,
            connection.provider
        ))
        .map_err(|_| Error::AccountsUnavailable)?;
        endpoint
            .query_pairs_mut()
            .append_pair("chatId", chat)
            .append_pair("connectionId", &connection.id)
            .append_pair("authorityEpoch", &connection.authority_epoch.to_string());
        let token = self
            .account
            .credential()
            .await
            .map_err(|_| Error::AccountsUnavailable)?;
        self.current()?;
        if token.subject != self.user {
            return Err(Error::Interrupted);
        }
        Ok((
            parts[2].into(),
            Credential {
                connection_id: format!(
                    "workspace:{}:{}:{}",
                    self.organization, connection.provider, connection.id
                ),
                access_token: token.access_token,
                authorization_generation: connection.authority_epoch.try_into().unwrap_or(0),
                route: Route {
                    endpoint: endpoint.into(),
                    protocol: connection.protocol,
                    subscription: false,
                    authentication: Authentication::Bearer,
                    betas: vec![],
                    capabilities: Capabilities {
                        images: true,
                        tools: true,
                        reasoning: true,
                        prompt_cache: true,
                    },
                    max_output_tokens: 16384,
                    allowed_reasoning: None,
                    tool_namespace: None,
                    include_encrypted_reasoning: false,
                    websocket: false,
                    client_version: None,
                },
            },
        ))
    }
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'))
}
fn supported(c: &Connection) -> bool {
    (c.provider.starts_with("custom-")
        && c.provider[7..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && matches!(
            c.protocol,
            Protocol::Messages | Protocol::Responses | Protocol::ChatCompletions
        ))
        || matches!(
            (c.provider.as_str(), c.protocol),
            ("claude", Protocol::Messages)
                | ("codex", Protocol::Responses)
                | ("grok", Protocol::ChatCompletions)
        )
}

#[cfg(test)]
mod policy_tests {
    use super::*;
    #[test]
    fn personal_key_policy_preserves_subscriptions_and_understands_namespaced_models() {
        let policy = serde_json::json!({"allowPersonalKeys":false,"allowedModels":["anthropic/claude-test","gpt-test"]});
        assert!(!WorkspaceModels::policy_allows(
            &policy,
            "api/gateway/anthropic/claude-test",
            true
        ));
        assert!(WorkspaceModels::policy_allows(
            &policy,
            "workspace/custom-key/anthropic/claude-test",
            false
        ));
        assert!(WorkspaceModels::policy_allows(
            &policy,
            "chatgpt/gpt-test",
            false
        ));
        assert!(!WorkspaceModels::policy_allows(
            &policy,
            "chatgpt/gpt-other",
            false
        ));
        assert!(valid_id("anthropic/claude-test"));
        assert!(supported(&Connection {
            id: "key".into(),
            authority_epoch: 1,
            provider: "custom-key".into(),
            protocol: Protocol::Responses,
            models: vec![]
        }));
    }
}
