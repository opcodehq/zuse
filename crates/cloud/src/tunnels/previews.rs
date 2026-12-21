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
    team_verified: tokio::sync::OnceCell<()>,
}
pub struct PublicationRoute {
    pub hostname: String,
    pub audience: String,
    pub team_domain: String,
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
            team_verified: tokio::sync::OnceCell::new_with(Some(())),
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
        anyhow::ensure!(
            config
                .publication_worker_service
                .as_deref()
                .is_none_or(|s| {
                    !s.is_empty()
                        && s.len() <= 63
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                }),
            "Invalid publication worker service"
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
            team_verified: tokio::sync::OnceCell::new(),
        }))
    }

    fn issuer(&self) -> String {
        format!("https://{}.cloudflareaccess.com", self.team)
    }

    /// Access signs every preview and publication session with the account's
    /// team domain, and the tunnel and preview proxy accept only `issuer()`.
    /// A wrong team name would otherwise show up only as a 502 after sign-in,
    /// so refuse to route anything until the team publishes signing keys.
    async fn verify_team(&self) -> Result<(), ApiError> {
        self.team_verified
            .get_or_try_init(|| async {
                let certs = format!("{}/cdn-cgi/access/certs", self.issuer());
                let status = match self.provider.http.get(&certs).send().await {
                    Ok(response) if response.status().is_success() => {
                        let keys = response.json::<Value>().await.ok();
                        if keys
                            .as_ref()
                            .and_then(|k| k["keys"].as_array())
                            .is_some_and(|k| !k.is_empty())
                        {
                            return Ok(());
                        }
                        "no signing keys".to_owned()
                    }
                    Ok(response) => response.status().to_string(),
                    Err(error) => error.without_url().to_string(),
                };
                tracing::error!(
                    team = %self.team,
                    %status,
                    "Preview Access team has no signing keys; check accessTeamName in the preview configuration"
                );
                Err(ApiError::unavailable("preview_access_team_invalid"))
            })
            .await
            .map(|_| ())
    }

    /// An Access-protected route to one runtime listener that only `subjects`
    /// can open. The hostname stays stable across runtimes; the tunnel is
    /// bound to the runtime incarnation in `binding_fingerprint`.
    pub async fn provision(
        &self,
        owner: &str,
        workspace: &str,
        service: &str,
        port: u16,
        binding_fingerprint: &str,
        subjects: &[String],
    ) -> Result<Allocation, ApiError> {
        self.verify_team().await?;
        let environment = format!("{workspace}-{service}");
        let (name, legacy_hostname) = self.provider.address(owner, &environment);
        let hostname = {
            use sha2::{Digest, Sha256};
            let route = format!("{:x}", Sha256::digest(name.as_bytes()));
            zuse_protocol::cloud_previews::hostname_label(workspace, &route[..16])
                .map(|label| format!("{label}.{}", self.provider.domain))
                .unwrap_or(legacy_hostname)
        };
        let rules:Vec<_>=subjects.iter().map(|subject|json!({"oidc":{"claim_name":"sub","claim_value":subject,"identity_provider_id":self.identity_provider}})).collect();
        let aud = self
            .protect(&name, &hostname, "Preview owner", "allow", json!(rules))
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
            issuer: self.issuer(),
        });
        Ok(allocation)
    }

    /// Routes a publication's hostname to the serving Worker behind Access:
    /// any signed-in person when private (the Worker then authorizes them),
    /// everyone when public.
    pub async fn publication(&self, id: &str, public: bool) -> Result<PublicationRoute, ApiError> {
        let service = self
            .publication_worker_service
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("publication_worker_not_configured"))?;
        self.verify_team().await?;
        let hostname = format!("p-{id}.{}", self.provider.domain);
        let (decision, include) = if public {
            ("bypass", json!([{"everyone":{}}]))
        } else {
            (
                "allow",
                json!([{"login_method":{"id":self.identity_provider}}]),
            )
        };
        let audience = self
            .protect(
                &format!("publication-{id}"),
                &hostname,
                "Publication access",
                decision,
                include,
            )
            .await?;
        self.provider.request(Method::PUT, &format!("/accounts/{}/workers/domains",self.provider.account),
            Some(json!({"hostname":hostname,"service":service,"environment":"production","zone_id":self.provider.zone}))).await?;
        Ok(PublicationRoute {
            hostname,
            audience,
            team_domain: self.issuer(),
        })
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
        let mut found = rows.iter().filter(|row| row["domain"] == hostname);
        match (found.next(), found.next()) {
            (_, Some(_)) => Err(invalid()),
            (row, None) => Ok(row.cloned()),
        }
    }

    /// Creates or updates the hostname's Access application with exactly one
    /// policy, and returns the audience its tokens carry.
    async fn protect(
        &self,
        name: &str,
        hostname: &str,
        policy_name: &str,
        decision: &str,
        include: Value,
    ) -> Result<String, ApiError> {
        let base = format!("/accounts/{}/access/apps", self.provider.account);
        // A day-long sign-in keeps viewers from bouncing through Access on every
        // reload. Revocation does not wait for it: the machine checks the current
        // subjects on each request and caps sockets at an hour.
        let body = json!({"name":name,"type":"self_hosted","domain":hostname,
            "session_duration":"24h","allowed_idps":[self.identity_provider],"auto_redirect_to_identity":true,
            "app_launcher_visible":false,"http_only_cookie_attribute":true});
        let app = if let Some(existing) = self.applications(hostname).await? {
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
        // Unexpected grants must not coexist with the managed policy.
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
    use super::super::tests::{Log, reply};
    use super::*;
    use axum::Router;
    use std::sync::Arc;
    use tokio::sync::Mutex;
    const BINDING: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const WORKSPACE: &str = "workspace_0123456789abcdef0123456789abcdef";
    const SERVICE: &str = "44444444-4444-4444-8444-444444444444";
    async fn fixture(results: Vec<Value>) -> (PreviewProvider, Log, tokio::task::JoinHandle<()>) {
        let log: Log = Arc::new(Mutex::new((results.into(), vec![])));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(reply).with_state(log.clone());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (PreviewProvider::for_test(origin), log, task)
    }
    fn owner_policy() -> Value {
        json!({"name":"Preview owner","decision":"allow","include":[{"oidc":{"claim_name":"sub","claim_value":"user-owner","identity_provider_id":"22222222-2222-4222-8222-222222222222"}}],"exclude":[],"require":[]})
    }
    /// Provider replies for one provisioning: Access app, policy, tunnel, DNS, token.
    fn replies(tunnel: &str, connector: &str, existing: Option<(&str, &str)>) -> Vec<Value> {
        let app = "11111111-1111-4111-8111-111111111111";
        let (apps, policies, records) = match existing {
            Some((name, hostname)) => (
                json!([{"id":app,"aud":"audience","name":name,"domain":hostname,"type":"self_hosted"}]),
                json!([{"id":"66666666-6666-4666-8666-666666666666","name":"Preview owner"}]),
                json!([{"id":"a".repeat(32),"name":hostname}]),
            ),
            None => (json!([]), json!([]), json!([])),
        };
        vec![
            apps,
            json!({"id":app,"aud":"audience"}),
            policies,
            owner_policy(),
            json!([]),
            json!({"id":tunnel}),
            json!({}),
            records,
            json!({"id":"a".repeat(32)}),
            json!(connector),
        ]
    }
    async fn provision(
        provider: &PreviewProvider,
        port: u16,
        binding: &str,
    ) -> Result<Allocation, ApiError> {
        provider
            .provision(
                "user-owner",
                WORKSPACE,
                SERVICE,
                port,
                binding,
                &["user-owner".into()],
            )
            .await
    }
    #[tokio::test]
    async fn access_policy_precedes_routing_and_runtime_replacement_isolates_the_tunnel() {
        let (first_tunnel, second_tunnel) = (
            "33333333-3333-4333-8333-333333333333",
            "55555555-5555-4555-8555-555555555555",
        );
        let (provider, log, task) = fixture(replies(first_tunnel, "first", None)).await;
        let first = provision(&provider, 41000, BINDING).await.unwrap();
        assert_eq!(first.connector_token.as_str(), "first");
        assert_eq!(
            zuse_protocol::cloud_previews::workspace_from_hostname(
                &first.hostname,
                &provider.provider.domain
            )
            .as_deref(),
            Some(WORKSPACE)
        );
        let (name, _) = provider
            .provider
            .address("user-owner", &format!("{WORKSPACE}-{SERVICE}"));
        log.lock().await.0.extend(replies(
            second_tunnel,
            "second",
            Some((&name, &first.hostname)),
        ));
        let second = provision(&provider, 42000, &"b".repeat(64)).await.unwrap();
        assert_eq!(first.hostname, second.hostname);
        assert_ne!(first.tunnel_id, second.tunnel_id);
        let log = log.lock().await;
        assert!(log.0.is_empty());
        assert_eq!(log.1.len(), 20);
        assert!(log.1[0].0.contains("/access/apps?"));
        assert_eq!(log.1[1].1["domain"], first.hostname);
        assert_eq!(log.1[1].1["type"], "self_hosted");
        assert_eq!(
            log.1[1].1["allowed_idps"],
            json!([provider.identity_provider])
        );
        assert_eq!(log.1[3].1["include"], owner_policy()["include"]);
        let ingress = &log.1[6].1["config"]["ingress"];
        assert_eq!(ingress[0]["hostname"], first.hostname);
        assert_eq!(
            ingress[0]["originRequest"]["access"],
            json!({"required":true,"teamName":"test","audTag":["audience"]})
        );
        assert_eq!(ingress[0]["service"], "http://127.0.0.1:41000");
        assert_eq!(ingress[1], json!({"service":"http_status:404"}));
        assert!(log.1[7].0.contains("/dns_records?"));
        assert_eq!(
            log.1[8].1["content"],
            format!("{first_tunnel}.cfargotunnel.com")
        );
        assert_eq!(log.1[0].0, log.1[10].0, "Access lookup keeps the hostname");
        assert!(
            log.1[11]
                .0
                .ends_with("11111111-1111-4111-8111-111111111111")
        );
        assert_ne!(
            log.1[4].0, log.1[14].0,
            "Tunnel lookup includes the binding"
        );
        assert_ne!(log.1[5].1["name"], log.1[15].1["name"]);
        assert!(log.1[16].0.contains(second_tunnel));
        assert_eq!(
            log.1[16].1["config"]["ingress"][0]["hostname"],
            first.hostname
        );
        assert_eq!(
            log.1[18].1["content"],
            format!("{second_tunnel}.cfargotunnel.com")
        );
        task.abort();
    }
    /// Making a publication public puts a bypass (everyone) on its own Access
    /// application, so the link opens without the Access sign-in; making it
    /// private again puts the sign-in policy back on the same application.
    /// Both keep the hostname routed to the publications Worker.
    #[tokio::test]
    async fn a_public_publication_bypasses_access_and_going_private_restores_sign_in() {
        let app = "11111111-1111-4111-8111-111111111111";
        let policy = "66666666-6666-4666-8666-666666666666";
        let id = "7ceea8a7-c674-4b5b-8540-9eb1471d9e1d";
        let hostname = format!("p-{id}.publish.example");
        let existing = json!([{"id":app,"aud":"audience","name":format!("publication-{id}"),"domain":hostname,"type":"self_hosted"}]);
        let public = json!({"name":"Publication access","decision":"bypass","include":[{"everyone":{}}],"exclude":[],"require":[]});
        let private = json!({"name":"Publication access","decision":"allow","include":[{"login_method":{"id":"22222222-2222-4222-8222-222222222222"}}],"exclude":[],"require":[]});
        let replies = |saved: &Value| {
            vec![
                existing.clone(),
                json!({"id":app,"aud":"audience"}),
                json!([{"id":policy,"name":"Publication access"}]),
                saved.clone(),
                json!({}),
            ]
        };
        let (provider, log, task) = fixture(replies(&public)).await;
        let route = provider.publication(id, true).await.unwrap();
        assert_eq!(route.hostname, hostname);
        log.lock().await.0.extend(replies(&private));
        provider.publication(id, false).await.unwrap();
        let log = log.lock().await;
        assert!(log.0.is_empty());
        assert_eq!(log.1.len(), 10);
        for (step, policy) in [(3, &public), (8, &private)] {
            assert!(
                log.1[step]
                    .0
                    .ends_with("/policies/66666666-6666-4666-8666-666666666666")
            );
            assert_eq!(log.1[step].1["decision"], policy["decision"]);
            assert_eq!(log.1[step].1["include"], policy["include"]);
            assert!(log.1[step + 1].0.ends_with("/workers/domains"));
            assert_eq!(log.1[step + 1].1["hostname"], hostname);
            assert_eq!(log.1[step + 1].1["service"], "zuse-publications");
        }
        task.abort();
    }
    #[tokio::test]
    async fn unrestricted_policies_and_malformed_audiences_never_create_routing() {
        let mut everyone = owner_policy();
        everyone["include"] = json!([{"everyone":{}}]);
        let app = "11111111-1111-4111-8111-111111111111";
        for replies in [
            vec![
                json!([]),
                json!({"id":app,"aud":"audience"}),
                json!([]),
                everyone,
            ],
            vec![json!([]), json!({"id":app,"aud":""})],
        ] {
            let count = replies.len();
            let (provider, log, task) = fixture(replies).await;
            let Err(error) = provision(&provider, 41000, BINDING).await else {
                panic!("Unsafe Access response accepted");
            };
            assert_eq!(error.code, "invalid_preview_access_response");
            assert!(!format!("{error:?}").contains("private"));
            let log = log.lock().await;
            assert_eq!(log.1.len(), count);
            assert!(
                log.1
                    .iter()
                    .all(|(path, _)| !path.contains("cfd_tunnel") && !path.contains("dns_records"))
            );
            task.abort();
        }
    }
}
