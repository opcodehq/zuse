//! Account-backed models billed by Zuse. Upstream credentials stay in the cloud.
use crate::{account::Account, harness_models::HarnessModel};
use serde::Deserialize;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use zuse_harness::{
    Error,
    transport::{Authentication, Capabilities, Credential, Protocol, Route},
};

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    id: String,
    label: String,
    context_window_tokens: u64,
    max_output_tokens: u32,
    reasoning: Vec<String>,
    input_micros_per_million: u64,
    output_micros_per_million: u64,
}
struct Cached {
    subject: String,
    workspace: Option<String>,
    at: Instant,
    models: Vec<Model>,
}
pub(crate) struct ManagedModels {
    account: Account,
    origin: String,
    workspace: Option<String>,
    http: reqwest::Client,
    cached: Mutex<Option<Cached>>,
}
impl ManagedModels {
    pub fn new(account: Account, origin: String, workspace: Option<String>) -> Result<Self, Error> {
        let url = reqwest::Url::parse(&origin)
            .map_err(|_| Error::paused("Invalid managed inference origin."))?;
        let loopback = url.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        if (url.scheme() != "https" && !(url.scheme() == "http" && loopback))
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
        {
            return Err(Error::paused("Managed inference requires an HTTPS origin."));
        }
        Ok(Self {
            account,
            workspace,
            origin: origin.trim_end_matches('/').into(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .build()
                .map_err(|_| Error::AccountsUnavailable)?,
            cached: Mutex::new(None),
        })
    }
    /// Billing follows the retained execution profile, including personal scope.
    fn endpoint(&self, operation: &str) -> Result<String, Error> {
        let mut url = reqwest::Url::parse(&self.origin).map_err(|_| Error::AccountsUnavailable)?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| Error::AccountsUnavailable)?;
            path.clear().push("v1");
            if let Some(workspace) = self.workspace.clone() {
                path.push("workspaces").push(&workspace);
            }
            path.push("inference").push(operation);
        }
        Ok(url.into())
    }
    async fn inventory(&self, force: bool) -> Result<Vec<Model>, Error> {
        let session = self.account.session_cancellation();
        let credential = self
            .account
            .credential()
            .await
            .map_err(|_| Error::AccountsUnavailable)?;
        let mut cached = self.cached.lock().await;
        if session.is_cancelled() {
            return Err(Error::Interrupted);
        }
        if !force
            && let Some(cached) = cached.as_ref()
            && cached.subject == credential.subject
            && cached.workspace == self.workspace.clone()
            && cached.at.elapsed() < Duration::from_secs(60)
        {
            return Ok(cached.models.clone());
        }
        let request = async {
            use futures::StreamExt;
            let response = self
                .http
                .get(self.endpoint("models")?)
                .bearer_auth(&credential.access_token)
                .send()
                .await
                .map_err(|_| Error::AccountsUnavailable)?;
            if !response.status().is_success() {
                return Err(Error::AccountsUnavailable);
            }
            let mut stream = response.bytes_stream();
            let mut bytes = Vec::new();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| Error::AccountsUnavailable)?;
                if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
                    return Err(Error::AccountsUnavailable);
                }
                bytes.extend_from_slice(&chunk);
            }
            #[derive(Deserialize)]
            struct Catalog {
                data: Vec<Model>,
            }
            let catalog: Catalog =
                serde_json::from_slice(&bytes).map_err(|_| Error::AccountsUnavailable)?;
            if catalog.data.len() > 128
                || catalog.data.iter().any(|m| {
                    m.id.is_empty() || m.context_window_tokens == 0 || m.max_output_tokens == 0
                })
            {
                return Err(Error::AccountsUnavailable);
            }
            Ok(catalog.data)
        };
        let models = tokio::select! { biased; _=session.cancelled()=>return Err(Error::Interrupted), result=request=>result? };
        *cached = Some(Cached {
            subject: credential.subject,
            workspace: self.workspace.clone(),
            at: Instant::now(),
            models: models.clone(),
        });
        Ok(models)
    }
    pub async fn models(&self, force: bool) -> Vec<HarnessModel> {
        self.inventory(force)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|m| HarnessModel {
                description: Some(format!(
                    "{} in · {} out / 1M",
                    dollars(m.input_micros_per_million),
                    dollars(m.output_micros_per_million)
                )),
                reasoning_levels: Some(
                    m.reasoning
                        .iter()
                        .filter_map(|r| serde_json::from_value(serde_json::json!(r)).ok())
                        .collect(),
                ),
                id: format!("managed/{}", m.id),
                label: m.label,
                context_window_tokens: Some(m.context_window_tokens),
                auto_compact_token_limit: None,
                effective_context_window_percent: None,
            })
            .collect()
    }
    pub async fn credential(&self, id: &str) -> Result<(String, Credential), Error> {
        let slug = id
            .strip_prefix("managed/")
            .ok_or(Error::AccountsUnavailable)?;
        let model = self
            .inventory(false)
            .await?
            .into_iter()
            .find(|m| m.id == slug)
            .ok_or(Error::AccountsUnavailable)?;
        let credential = self
            .account
            .credential()
            .await
            .map_err(|_| Error::AccountsUnavailable)?;
        let route = Route {
            endpoint: self.endpoint("responses")?,
            protocol: Protocol::Responses,
            subscription: false,
            authentication: Authentication::ManagedInference,
            betas: vec![],
            capabilities: Capabilities {
                images: false,
                tools: true,
                reasoning: !model.reasoning.is_empty(),
                prompt_cache: false,
            },
            max_output_tokens: model.max_output_tokens,
            allowed_reasoning: if model.reasoning.is_empty() {
                None
            } else {
                Some(model.reasoning)
            },
            tool_namespace: None,
            include_encrypted_reasoning: false,
        };
        Ok((
            slug.into(),
            Credential {
                // Broker affinity is scoped to the retained execution profile.
                connection_id: match self.workspace.clone() {
                    Some(workspace) => format!("managed/{}/{workspace}", credential.subject),
                    None => format!("managed/{}", credential.subject),
                },
                access_token: credential.access_token,
                authorization_generation: 0,
                route,
            },
        ))
    }
    pub(super) async fn request(
        &self,
        connection_id: &str,
        mut input: zuse_harness::ModelInput,
        wire: &dyn crate::harness_models::Wire,
    ) -> Result<zuse_harness::ModelOutput, Error> {
        use crate::harness_models::AccountCredential;
        let session = self.account.session_cancellation();
        let (model, credential) = self.credential(&input.model).await?;
        if credential.connection_id != connection_id {
            return Err(Error::AccountsUnavailable);
        }
        input.model = model;
        let request = wire.request(
            input,
            AccountCredential {
                connection_id: credential.connection_id,
                provider: "managed".into(),
                access_token: credential.access_token,
                authorization_generation: credential.authorization_generation,
                route: Some(credential.route),
            },
        );
        let result = tokio::select! { biased; _=session.cancelled()=>Err(Error::Interrupted), result=request=>result };
        // Authentication is refreshed by Account on the next explicit request.
        // Do not persist broker health for managed credentials.
        // A gateway failure can follow an admitted billable request. Surface it
        // without the subscription broker's automatic generation retry.
        result.map_err(|error| match error {
            Error::Model { code, .. } => Error::Model {
                code: format!("managed_inference_{code}"),
                status: None,
            },
            error => error,
        })
    }
}

/// "$1.40", keeping sub-cent rates readable ("$0.075").
fn dollars(micros: u64) -> String {
    let cents = micros as f64 / 10_000.;
    if cents.fract() == 0. {
        format!("${:.2}", cents / 100.)
    } else {
        let text = format!("${:.4}", cents / 100.);
        text.trim_end_matches('0').to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, routing::get};
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[tokio::test]
    async fn a_team_workspace_bills_inference_to_its_pooled_credits() {
        let router = Router::new().route(
            "/v1/workspaces/org-1/inference/models",
            get(|| async {
                Json(json!({"data":[{"id":"fixture/model","label":"Fixture","contextWindowTokens":10000,"maxOutputTokens":100,"reasoning":[],"inputMicrosPerMillion":1000000,"outputMicrosPerMillion":2000000}]}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let account = Account::fixture_signed_in(directory.path(), origin.clone(), "user-fixture")
            .for_workspace("org-1".into(), "membership-1".into());
        let managed = ManagedModels::new(account, origin.clone(), Some("org-1".into())).unwrap();
        assert_eq!(managed.models(false).await[0].id, "managed/fixture/model");
        let (_, credential) = managed.credential("managed/fixture/model").await.unwrap();
        assert_eq!(
            credential.route.endpoint,
            format!("{origin}/v1/workspaces/org-1/inference/responses")
        );
        assert_eq!(credential.connection_id, "managed/user-fixture/org-1");
        task.abort();
    }

    #[tokio::test]
    async fn inventory_uses_account_auth_caches_and_signout_retires_credentials() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let router=Router::new().route("/v1/inference/models",get(move |headers: axum::http::HeaderMap| {
            let seen=seen.clone(); async move {
                assert!(headers["authorization"].to_str().unwrap().starts_with("Bearer fixture."));
                seen.fetch_add(1,Ordering::SeqCst);
                Json(json!({"data":[{"id":"fixture/model","label":"Fixture","contextWindowTokens":10000,"maxOutputTokens":100,"reasoning":["max"],"inputMicrosPerMillion":1000000,"outputMicrosPerMillion":2000000}]}))
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let account = Account::fixture_signed_in(directory.path(), origin.clone(), "user-fixture");
        let managed = ManagedModels::new(account.clone(), origin.clone(), None).unwrap();
        account
            .publish_workspace_membership("user-fixture", "org-later", "member-later")
            .unwrap();
        assert_eq!(
            managed.endpoint("responses").unwrap(),
            format!("{origin}/v1/inference/responses")
        );
        let models = managed.models(false).await;
        assert_eq!(models[0].id, "managed/fixture/model");
        assert_eq!(
            models[0].reasoning_levels,
            Some(vec![zuse_protocol::ReasoningLevel::Max])
        );
        assert!(
            models[0]
                .description
                .as_ref()
                .unwrap()
                .starts_with("$1.00 in · ")
        );
        let (slug, credential) = managed.credential("managed/fixture/model").await.unwrap();
        assert_eq!(slug, "fixture/model");
        assert_eq!(
            credential.route.authentication,
            Authentication::ManagedInference
        );
        assert_eq!(credential.connection_id, "managed/user-fixture");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        managed.models(true).await;
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        account.sign_out().unwrap();
        assert!(managed.models(false).await.is_empty());
        assert!(managed.credential("managed/fixture/model").await.is_err());
        task.abort();
    }
    #[test]
    fn remote_insecure_and_credentialed_origins_are_refused() {
        let directory = tempfile::tempdir().unwrap();
        let account =
            Account::fixture_signed_in(directory.path(), "https://example.test".into(), "fixture");
        for origin in [
            "http://example.test",
            "https://key@example.test",
            "https://example.test/path",
            "https://example.test?key=fixture",
        ] {
            assert!(ManagedModels::new(account.clone(), origin.into(), None).is_err());
        }
    }

    #[test]
    fn prices_read_as_dollars_per_million_tokens() {
        assert_eq!(dollars(1_400_000), "$1.40");
        assert_eq!(dollars(400_000), "$0.40");
        assert_eq!(dollars(75_000), "$0.075");
        assert_eq!(dollars(15_000_000), "$15.00");
    }
}
