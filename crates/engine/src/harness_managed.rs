//! Managed inference transport for hosted runtimes.
use crate::harness_models::{HarnessModel, ManagedInferenceCredentials};
use serde::Deserialize;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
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
    at: Instant,
    models: Vec<Model>,
}
pub(crate) struct ManagedModels {
    computer: String,
    credentials: Arc<dyn ManagedInferenceCredentials>,
    cancel: CancellationToken,
    origin: String,
    http: reqwest::Client,
    cached: Mutex<Option<Cached>>,
}
impl ManagedModels {
    pub(crate) fn new(
        computer: String,
        origin: String,
        credentials: Arc<dyn ManagedInferenceCredentials>,
        cancel: CancellationToken,
    ) -> Result<Self, Error> {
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
            computer,
            credentials,
            cancel,
            origin: origin.trim_end_matches('/').into(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .build()
                .map_err(|_| Error::AccountsUnavailable)?,
            cached: Mutex::new(None),
        })
    }
    fn endpoint(&self, operation: &str) -> String {
        format!("{}/v1/inference/{operation}", self.origin)
    }
    async fn token(&self) -> Result<zeroize::Zeroizing<String>, Error> {
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(Error::Interrupted),
            token = self.credentials.token() => token.ok_or(Error::AccountsUnavailable),
        }
    }
    async fn inventory(&self, force: bool) -> Result<Vec<Model>, Error> {
        let token = self.token().await?;
        let mut cached = self.cached.lock().await;
        if self.cancel.is_cancelled() {
            return Err(Error::Interrupted);
        }
        if !force
            && let Some(cached) = cached.as_ref()
            && cached.at.elapsed() < Duration::from_secs(60)
        {
            return Ok(cached.models.clone());
        }
        let request = async {
            use futures::StreamExt;
            let response = self
                .http
                .get(self.endpoint("models"))
                .bearer_auth(token.as_str())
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
            if catalog.data.len() > 512
                || catalog.data.iter().any(|m| {
                    m.id.is_empty() || m.context_window_tokens == 0 || m.max_output_tokens == 0
                })
            {
                return Err(Error::AccountsUnavailable);
            }
            Ok(catalog.data)
        };
        let models = tokio::select! { biased; _=self.cancel.cancelled()=>return Err(Error::Interrupted), result=request=>result? };
        *cached = Some(Cached {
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
        let token = self.token().await?;
        let route = Route {
            endpoint: self.endpoint("responses"),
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
            websocket: false,
            client_version: None,
        };
        Ok((
            slug.into(),
            Credential {
                // Broker affinity is scoped to the retained execution profile.
                connection_id: format!("managed/{}", self.computer),
                access_token: token.to_string(),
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
        let result = tokio::select! { biased; _=self.cancel.cancelled()=>Err(Error::Interrupted), result=request=>result };
        // Do not persist broker health for managed credentials.
        // A gateway failure can follow an admitted billable request. Surface it
        // without the subscription broker's automatic generation retry.
        result.map_err(|error| match error {
            // The credits provider refused the request before generating
            // anything; the chat says so without the provider's details.
            Error::Model { code, .. }
                if code == zuse_protocol::cloud_catalog::INFERENCE_PAYMENT_REQUIRED =>
            {
                Error::Tool(zuse_protocol::cloud_catalog::CREDITS_UNAVAILABLE_MESSAGE.into())
            }
            Error::Model { code, .. } if code == "cloud_usage_cap_reached" => {
                Error::paused(USAGE_CAP_REACHED)
            }
            Error::Model { code, .. } if code == "cloud_member_limit_reached" => {
                Error::paused(MEMBER_LIMIT_REACHED)
            }
            Error::Model { code, .. } => Error::Model {
                code: format!("managed_inference_{code}"),
                status: None,
            },
            error => error,
        })
    }
}

/// Credit models and Cloud computers share the plan's allowance and cap.
pub(crate) const MEMBER_LIMIT_REACHED: &str = "You've used your monthly limit in this workspace, which covers Cloud computers and credit models. Ask a workspace admin to raise it.";
pub(crate) const USAGE_CAP_REACHED: &str = "Your Cloud plan's usage for this period is used up, including pay as you go up to your cap. Raise the cap in Settings → Billing to keep using credit models.";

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
pub(crate) struct FixtureGrant;

#[cfg(test)]
#[async_trait::async_trait]
impl ManagedInferenceCredentials for FixtureGrant {
    async fn token(&self) -> Option<zeroize::Zeroizing<String>> {
        Some(zeroize::Zeroizing::new("zuse-inference.fixture".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, routing::get};
    use serde_json::json;

    #[tokio::test]
    async fn hosted_catalog_has_all_models_and_uses_workload_auth() {
        let router = Router::new().route(
            "/v1/inference/models",
            get(|headers: axum::http::HeaderMap| async move {
                assert_eq!(headers["authorization"], "Bearer zuse-inference.fixture");
                let data: Vec<_> = (0..191).map(|index| json!({
                "id": format!("fixture/{index}"), "label": "Fixture",
                "contextWindowTokens": 10000, "maxOutputTokens": 100, "reasoning": ["max"],
                "inputMicrosPerMillion": 1000000, "outputMicrosPerMillion": 2000000
            })).collect();
                Json(json!({"data":data}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let cancel = CancellationToken::new();
        let managed = ManagedModels::new(
            "computer".into(),
            origin.clone(),
            Arc::new(FixtureGrant),
            cancel.clone(),
        )
        .unwrap();
        assert_eq!(managed.models(false).await.len(), 191);
        let (slug, credential) = managed.credential("managed/fixture/190").await.unwrap();
        assert_eq!(slug, "fixture/190");
        assert_eq!(credential.connection_id, "managed/computer");
        assert_eq!(credential.access_token, "zuse-inference.fixture");
        assert_eq!(
            credential.route.endpoint,
            format!("{origin}/v1/inference/responses")
        );
        assert_eq!(
            credential.route.authentication,
            Authentication::ManagedInference
        );
        cancel.cancel();
        assert!(managed.credential("managed/fixture/190").await.is_err());
        task.abort();
    }

    #[test]
    fn remote_insecure_and_credentialed_origins_are_refused() {
        for origin in [
            "http://example.test",
            "https://key@example.test",
            "https://example.test/path",
            "https://example.test?key=fixture",
        ] {
            assert!(
                ManagedModels::new(
                    "computer".into(),
                    origin.into(),
                    Arc::new(FixtureGrant),
                    CancellationToken::new()
                )
                .is_err()
            );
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
