//! Preview-specific Access applications are reconciled before public routing exists.
use super::{Allocation, Provider};
use crate::error::ApiError;
use reqwest::Method;
use serde_json::{Value, json};

pub struct PreviewProvider {
    provider: Provider,
    identity_provider: String,
    team: String,
    publication_worker_service: Option<String>,
}
impl PreviewProvider {
    #[cfg(test)]
    pub(crate) fn for_test(origin: String) -> Self {
        let mut provider = Provider::new(
            "test-token".into(),
            "b".repeat(32),
            "c".repeat(32),
            "publish.example".into(),
            "test".into(),
        )
        .unwrap();
        assert!(origin.starts_with("http://127.0.0.1:"));
        provider.test_origin = Some(origin);
        provider.http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap();
        Self {
            provider,
            identity_provider: "22222222-2222-4222-8222-222222222222".into(),
            team: "test".into(),
            publication_worker_service: Some("zuse-publications".into()),
        }
    }

    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let Some(path) = std::env::var_os("ZUSE_CLOUD_PREVIEW_CONFIG_FILE") else {
            return Ok(None);
        };
        let metadata = std::fs::metadata(&path)?;
        anyhow::ensure!(
            metadata.is_file() && metadata.len() <= 16384,
            "Invalid preview configuration file"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            anyhow::ensure!(
                metadata.permissions().mode() & 0o077 == 0,
                "Preview configuration must be owner-readable only"
            );
        }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Config {
            token: String,
            account_id: String,
            zone_id: String,
            base_domain: String,
            namespace: String,
            access_identity_provider_id: String,
            access_team_name: String,
            #[serde(default)]
            publication_worker_service: Option<String>,
        }
        let raw = zeroize::Zeroizing::new(std::fs::read_to_string(path)?);
        let config: Config = serde_json::from_str(&raw)
            .map_err(|_| anyhow::anyhow!("Invalid preview configuration"))?;
        anyhow::ensure!(
            uuid::Uuid::parse_str(&config.access_identity_provider_id).is_ok(),
            "Invalid preview identity provider"
        );
        let team = &config.access_team_name;
        anyhow::ensure!(
            !team.is_empty()
                && team.len() <= 63
                && !team.starts_with('-')
                && !team.ends_with('-')
                && team
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "Invalid preview Access team"
        );
        let provider = Provider::new(
            config.token,
            config.account_id,
            config.zone_id,
            config.base_domain,
            config.namespace,
        )
        .map_err(|_| anyhow::anyhow!("Invalid preview tunnel configuration"))?;
        if let Some(execution) = Provider::from_env()? {
            anyhow::ensure!(
                execution.domain != provider.domain || execution.namespace != provider.namespace,
                "Preview routes require a separate domain or namespace"
            );
        }
        Ok(Some(Self {
            provider,
            identity_provider: config.access_identity_provider_id,
            team: config.access_team_name,
            publication_worker_service: config.publication_worker_service,
        }))
    }

    pub async fn provision(
        &self,
        owner: &str,
        workspace: &str,
        service: &str,
        port: u16,
        binding_fingerprint: &str,
    ) -> Result<Allocation, ApiError> {
        if owner.starts_with("organization:") {
            return Err(ApiError::forbidden("preview_personal_account_required"));
        }
        self.provision_subjects(
            owner,
            workspace,
            service,
            port,
            binding_fingerprint,
            &[owner.to_owned()],
        )
        .await
    }

    pub async fn provision_subjects(
        &self,
        owner: &str,
        workspace: &str,
        service: &str,
        port: u16,
        binding_fingerprint: &str,
        subjects: &[String],
    ) -> Result<Allocation, ApiError> {
        let valid = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        };
        let owner_identity = owner.strip_prefix("organization:").unwrap_or(owner);
        if !valid(owner_identity)
            || !valid(workspace)
            || uuid::Uuid::parse_str(service).is_err()
            || binding_fingerprint.len() != 64
            || !binding_fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
            || port < 1024
            || matches!(port, 7331 | 27665 | 27666 | 27667)
            || subjects.is_empty()
            || subjects.len() > 1000
            || subjects.iter().any(|s| !valid(s))
        {
            return Err(ApiError::bad_request("invalid_cloud_previews"));
        }
        let environment = format!("{workspace}-{service}");
        let (name, legacy_hostname) = self.provider.address(owner, &environment);
        let hostname = {
            use sha2::{Digest, Sha256};
            let route = format!("{:x}", Sha256::digest(name.as_bytes()));
            zuse_protocol::cloud_previews::hostname_label(workspace, &route[..16])
                .map(|label| format!("{label}.{}", self.provider.domain))
                .unwrap_or(legacy_hostname)
        };
        if hostname.len() > 253 {
            return Err(ApiError::bad_request("invalid_tunnel_hostname"));
        }
        let rules:Vec<_>=subjects.iter().map(|subject|json!({"oidc":{"claim_name":"sub","claim_value":subject,"identity_provider_id":self.identity_provider}})).collect();
        let aud = self
            .protect_rules(&name, &hostname, "Preview owner", "allow", json!(rules))
            .await?;
        let (tunnel_name, _) = self
            .provider
            .address(owner, &format!("{environment}-{binding_fingerprint}"));
        let mut allocation = self
            .provider
            .provision_named_origin(
                tunnel_name,
                hostname,
                port,
                Some(json!({"required":true,"teamName":self.team,"audTag":[aud]})),
            )
            .await?;
        allocation.access = Some(zuse_protocol::cloud_previews::AccessScope {
            subjects: subjects.to_vec(),
            audience: aud,
            issuer: format!("https://{}.cloudflareaccess.com", self.team),
        });
        Ok(allocation)
    }

    pub async fn provision_publication(
        &self,
        owner: &str,
        publication: &str,
    ) -> Result<PublicationRoute, ApiError> {
        let service = self
            .publication_worker_service
            .as_ref()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 63
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            .ok_or_else(|| ApiError::unavailable("publication_worker_not_configured"))?;
        let hostname = self.publication_hostname(owner, publication)?;
        let name = format!("publication-{publication}");
        let audience = if let Some(app) = self.applications(&hostname).await? {
            if app["name"] != name || app["type"] != "self_hosted" {
                return Err(invalid());
            }
            app["aud"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .ok_or_else(invalid)?
                .to_owned()
        } else {
            self.protect_rules(
                &name,
                &hostname,
                "Publication access",
                "allow",
                json!([{"login_method":{"id":self.identity_provider}}]),
            )
            .await?
        };
        self.provider.request(Method::PUT, &format!("/accounts/{}/workers/domains",self.provider.account),
            Some(json!({"hostname":hostname,"service":service,"environment":"production","zone_id":self.provider.zone}))).await?;
        Ok(PublicationRoute {
            hostname,
            audience,
            team_domain: format!("https://{}.cloudflareaccess.com", self.team),
        })
    }

    pub async fn set_publication_public(
        &self,
        owner: &str,
        publication: &str,
        public: bool,
    ) -> Result<PublicationRoute, ApiError> {
        let hostname = self.publication_hostname(owner, publication)?;
        let name = format!("publication-{publication}");
        let (decision, include) = if public {
            ("bypass", json!([{"everyone":{}}]))
        } else {
            (
                "allow",
                json!([{"login_method":{"id":self.identity_provider}}]),
            )
        };
        let audience = self
            .protect_rules(&name, &hostname, "Publication access", decision, include)
            .await?;
        Ok(PublicationRoute {
            hostname,
            audience,
            team_domain: format!("https://{}.cloudflareaccess.com", self.team),
        })
    }

    fn publication_hostname(&self, owner: &str, id: &str) -> Result<String, ApiError> {
        if owner.is_empty()
            || owner.len() > 256
            || uuid::Uuid::parse_str(id).is_err()
            || id.len() != 36
        {
            return Err(ApiError::bad_request("invalid_publication"));
        }
        Ok(format!("p-{id}.{}", self.provider.domain))
    }

    async fn applications(&self, hostname: &str) -> Result<Option<Value>, ApiError> {
        let rows = self
            .provider
            .request(
                Method::GET,
                &format!(
                    "/accounts/{}/access/apps?domain={hostname}&exact=true&per_page=100",
                    self.provider.account
                ),
                None,
            )
            .await?;
        let rows = rows
            .as_array()
            .filter(|rows| rows.len() < 100)
            .ok_or_else(invalid)?;
        let mut found = None;
        for row in rows {
            if row["domain"] == hostname {
                if found.is_some() {
                    return Err(invalid());
                }
                found = Some(row.clone());
            }
        }
        Ok(found)
    }

    async fn protect_rules(
        &self,
        name: &str,
        hostname: &str,
        policy_name: &str,
        decision: &str,
        include: Value,
    ) -> Result<String, ApiError> {
        let base = format!("/accounts/{}/access/apps", self.provider.account);
        let existing = self.applications(hostname).await?;
        let body = json!({"name":name,"type":"self_hosted","domain":hostname,
            "session_duration":"5m","allowed_idps":[self.identity_provider],"auto_redirect_to_identity":true,
            "app_launcher_visible":false,"http_only_cookie_attribute":true});
        let app = if let Some(existing) = existing {
            if existing["type"] != "self_hosted" || existing["name"] != name {
                return Err(invalid());
            }
            let id = identifier(&existing, "id")?;
            self.provider
                .request(Method::PUT, &format!("{base}/{id}"), Some(body))
                .await?
        } else {
            self.provider
                .request(Method::POST, &base, Some(body))
                .await?
        };
        let id = identifier(&app, "id")?;
        let aud = app["aud"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 256
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            .ok_or_else(invalid)?
            .to_owned();
        let policies = format!("{base}/{id}/policies");
        let rows = self.provider.request(Method::GET, &policies, None).await?;
        let rows = rows.as_array().ok_or_else(invalid)?;
        // Unexpected grants must not coexist with the owner-only policy.
        if rows.len() > 1 || rows.first().is_some_and(|p| p["name"] != policy_name) {
            return Err(ApiError::unavailable("preview_access_policy_conflict"));
        }
        let policy = json!({"name":policy_name,"decision":decision,"precedence":1,
            "include":include,
            "exclude":[],"require":[]});
        let (method, path) = if let Some(existing) = rows.first() {
            (
                Method::PUT,
                format!("{policies}/{}", identifier(existing, "id")?),
            )
        } else {
            (Method::POST, policies)
        };
        let saved = self
            .provider
            .request(method, &path, Some(policy.clone()))
            .await?;
        // Fail closed if the provider did not retain the exact identity rule.
        if saved["decision"] != policy["decision"]
            || saved["include"] != policy["include"]
            || saved["exclude"].as_array().is_none_or(|v| !v.is_empty())
            || saved["require"].as_array().is_none_or(|v| !v.is_empty())
        {
            return Err(invalid());
        }
        Ok(aud)
    }
}
fn invalid() -> ApiError {
    ApiError::unavailable("invalid_preview_access_response")
}
fn identifier<'a>(value: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    value[key]
        .as_str()
        .filter(|s| uuid::Uuid::parse_str(s).is_ok())
        .ok_or_else(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::State, http::Uri};
    use std::{collections::VecDeque, sync::Arc};
    use tokio::sync::Mutex;
    const BINDING: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    type Log = Arc<Mutex<(VecDeque<Value>, Vec<(String, Value)>)>>;
    async fn reply(State(log): State<Log>, uri: Uri, body: axum::body::Bytes) -> Json<Value> {
        let mut log = log.lock().await;
        log.1.push((
            uri.to_string(),
            if body.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&body).unwrap()
            },
        ));
        Json(
            json!({"success":true,"result":log.0.pop_front().expect("Unexpected provider request")}),
        )
    }
    async fn fixture(results: Vec<Value>) -> (PreviewProvider, Log, tokio::task::JoinHandle<()>) {
        let log = Arc::new(Mutex::new((results.into(), vec![])));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(reply).with_state(log.clone());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut provider = Provider::new(
            "private-api-key".into(),
            "b".repeat(32),
            "c".repeat(32),
            "previews.example".into(),
            "preview-staging".into(),
        )
        .unwrap();
        provider.test_origin = Some(origin);
        provider.http = reqwest::Client::new();
        (
            PreviewProvider {
                provider,
                identity_provider: "22222222-2222-4222-8222-222222222222".into(),
                team: "team".into(),
                publication_worker_service: Some("zuse-publications".into()),
            },
            log,
            task,
        )
    }
    fn owner_policy() -> Value {
        json!({"name":"Preview owner","decision":"allow","include":[{"oidc":{"claim_name":"sub","claim_value":"user-owner","identity_provider_id":"22222222-2222-4222-8222-222222222222"}}],"exclude":[],"require":[]})
    }
    #[tokio::test]
    async fn access_owner_policy_precedes_tunnel_and_dns_and_connector_grant() {
        let app = "11111111-1111-4111-8111-111111111111";
        let tunnel = "33333333-3333-4333-8333-333333333333";
        let (provider, log, task) = fixture(vec![
            json!([]),
            json!({"id":app,"aud":"audience"}),
            json!([]),
            owner_policy(),
            json!([]),
            json!({"id":tunnel}),
            json!({}),
            json!([]),
            json!({"id":"a".repeat(32)}),
            json!("private-connector"),
        ])
        .await;
        let allocation = provider
            .provision(
                "user-owner",
                "workspace_0123456789abcdef0123456789abcdef",
                "44444444-4444-4444-8444-444444444444",
                41000,
                BINDING,
            )
            .await
            .unwrap();
        assert_eq!(allocation.connector_token.as_str(), "private-connector");
        assert_eq!(
            zuse_protocol::cloud_previews::workspace_from_hostname(
                &allocation.hostname,
                &provider.provider.domain
            )
            .as_deref(),
            Some("workspace_0123456789abcdef0123456789abcdef")
        );
        let log = log.lock().await;
        assert_eq!(log.1[1].1["domain"], allocation.hostname);
        assert_eq!(
            log.1[6].1["config"]["ingress"][0]["hostname"],
            allocation.hostname
        );
        assert!(log.0.is_empty());
        assert_eq!(log.1.len(), 10);
        assert!(log.1[0].0.contains("/access/apps?"));
        assert_eq!(log.1[1].1["type"], "self_hosted");
        assert_eq!(
            log.1[1].1["allowed_idps"],
            json!([provider.identity_provider])
        );
        assert_eq!(log.1[3].1["include"], owner_policy()["include"]);
        let ingress = &log.1[6].1["config"]["ingress"];
        assert_eq!(
            ingress[0]["originRequest"]["access"],
            json!({"required":true,"teamName":"team","audTag":["audience"]})
        );
        assert_eq!(ingress[0]["service"], "http://127.0.0.1:41000");
        assert_eq!(ingress[1], json!({"service":"http_status:404"}));
        assert!(log.1[7].0.contains("/dns_records?"));
        task.abort();
    }
    #[tokio::test]
    async fn runtime_replacement_keeps_access_hostname_and_switches_to_an_isolated_tunnel() {
        let workspace = "workspace_0123456789abcdef0123456789abcdef";
        let app = "11111111-1111-4111-8111-111111111111";
        let first_tunnel = "33333333-3333-4333-8333-333333333333";
        let second_tunnel = "55555555-5555-4555-8555-555555555555";
        let service = "44444444-4444-4444-8444-444444444444";
        let dns = "a".repeat(32);
        let (provider, log, task) = fixture(vec![
            json!([]),
            json!({"id":app,"aud":"audience"}),
            json!([]),
            owner_policy(),
            json!([]),
            json!({"id":first_tunnel}),
            json!({}),
            json!([]),
            json!({"id":dns}),
            json!("first-connector"),
        ])
        .await;
        let first = provider
            .provision("user-owner", workspace, service, 41000, BINDING)
            .await
            .unwrap();
        let (name, _) = provider
            .provider
            .address("user-owner", &format!("{workspace}-{service}"));
        let hostname = first.hostname.clone();
        log.lock().await.0.extend([
            json!([{"id":app,"aud":"audience","name":name,"domain":hostname,"type":"self_hosted"}]),
            json!({"id":app,"aud":"audience"}),
            json!([{"id":"66666666-6666-4666-8666-666666666666","name":"Preview owner"}]),
            owner_policy(),
            json!([]),
            json!({"id":second_tunnel}),
            json!({}),
            json!([{"id":dns,"name":hostname}]),
            json!({"id":dns}),
            json!("second-connector"),
        ]);
        let second = provider
            .provision("user-owner", workspace, service, 42000, &"b".repeat(64))
            .await
            .unwrap();
        assert_eq!(first.hostname, second.hostname);
        assert_ne!(first.tunnel_id, second.tunnel_id);
        assert_ne!(
            first.connector_token.as_str(),
            second.connector_token.as_str()
        );
        let log = log.lock().await;
        assert_eq!(log.1.len(), 20);
        assert!(log.0.is_empty());
        assert_eq!(
            log.1[0].0, log.1[10].0,
            "Access lookup must retain the public hostname"
        );
        assert_eq!(log.1[1].1["domain"], log.1[11].1["domain"]);
        assert!(
            log.1[11].0.ends_with(app),
            "The existing Access application must be updated"
        );
        assert_ne!(
            log.1[4].0, log.1[14].0,
            "Tunnel lookup must include the authenticated binding"
        );
        assert_ne!(log.1[5].1["name"], log.1[15].1["name"]);
        assert_eq!(
            log.1[8].1["content"],
            format!("{first_tunnel}.cfargotunnel.com")
        );
        assert_eq!(
            log.1[18].1["content"],
            format!("{second_tunnel}.cfargotunnel.com")
        );
        assert!(log.1[16].0.contains(second_tunnel));
        assert_eq!(
            log.1[16].1["config"]["ingress"][0]["hostname"],
            first.hostname
        );
        task.abort();
    }
    #[tokio::test]
    async fn malformed_access_identity_policy_never_creates_routing() {
        let mut wrong = owner_policy();
        wrong["include"] = json!([{"everyone":{}}]);
        let (provider, log, task) = fixture(vec![
            json!([]),
            json!({"id":"11111111-1111-4111-8111-111111111111","aud":"audience"}),
            json!([]),
            wrong,
        ])
        .await;
        let error = match provider
            .provision(
                "user-owner",
                "workspace",
                "44444444-4444-4444-8444-444444444444",
                41000,
                BINDING,
            )
            .await
        {
            Ok(_) => panic!("Unrestricted policy accepted"),
            Err(error) => error,
        };
        assert_eq!(error.code, "invalid_preview_access_response");
        let log = log.lock().await;
        assert_eq!(log.1.len(), 4);
        assert!(
            log.1
                .iter()
                .all(|(path, _)| !path.contains("cfd_tunnel") && !path.contains("dns_records"))
        );
        assert!(!format!("{error:?}").contains("private"));
        task.abort();
    }
    #[tokio::test]
    async fn malformed_audience_and_organization_ownership_fail_closed() {
        let (provider, log, task) = fixture(vec![
            json!([]),
            json!({"id":"11111111-1111-4111-8111-111111111111","aud":""}),
        ])
        .await;
        assert!(
            provider
                .provision(
                    "organization:org",
                    "workspace",
                    "44444444-4444-4444-8444-444444444444",
                    41000,
                    BINDING,
                )
                .await
                .is_err()
        );
        assert!(log.lock().await.1.is_empty());
        assert!(
            provider
                .provision(
                    "user-owner",
                    "workspace",
                    "44444444-4444-4444-8444-444444444444",
                    41000,
                    BINDING,
                )
                .await
                .is_err()
        );
        assert_eq!(log.lock().await.1.len(), 2);
        task.abort();
    }
}

pub struct PublicationRoute {
    pub hostname: String,
    pub audience: String,
    pub team_domain: String,
}
