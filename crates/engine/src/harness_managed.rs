//! Managed inference through the Zuse server.
//!
//! On a cloud computer ([`Placement::Cloud`]) it lists and runs every credit
//! model with the computer's workload grant. On the user's own computer
//! ([`Placement::Local`]) it lists and runs only the Unlimited models the
//! account's add-on covers, with the member's session; the server refuses
//! credit models there ([`zuse_protocol::model_offer`]).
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
use zuse_protocol::model_offer::{self, Placement};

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
    /// The model views images. Absent (an older server, or a model the
    /// operator has not marked) means it does not: its requests carry a note
    /// in place of each image rather than failing.
    #[serde(default)]
    images: bool,
}
struct Cached {
    at: Instant,
    /// The workspace the list was read for ([`Placement::Local`]).
    workspace: Option<String>,
    models: Vec<Model>,
}
pub(crate) struct ManagedModels {
    computer: String,
    placement: Placement,
    credentials: Arc<dyn ManagedInferenceCredentials>,
    cancel: CancellationToken,
    origin: String,
    http: reqwest::Client,
    cached: Mutex<Option<Cached>>,
}
impl ManagedModels {
    /// A cloud computer's credit models, with its workload grant.
    pub(crate) fn new(
        computer: String,
        origin: String,
        credentials: Arc<dyn ManagedInferenceCredentials>,
        cancel: CancellationToken,
    ) -> Result<Self, Error> {
        Self::at(Placement::Cloud, computer, origin, credentials, cancel)
    }
    /// The Unlimited models of the user's own computer, with the member's
    /// session. Against a server without the local routes it lists nothing.
    pub(crate) fn local(
        origin: String,
        credentials: Arc<dyn ManagedInferenceCredentials>,
        cancel: CancellationToken,
    ) -> Result<Self, Error> {
        Self::at(
            Placement::Local,
            "local".into(),
            origin,
            credentials,
            cancel,
        )
    }
    fn at(
        placement: Placement,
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
            placement,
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
    fn endpoint(&self, operation: &str, workspace: Option<&str>) -> Result<String, Error> {
        Ok(match (self.placement, workspace) {
            (Placement::Cloud, _) => format!("{}/v1/inference/{operation}", self.origin),
            (Placement::Local, None) => {
                format!("{}/v1/inference/local/{operation}", self.origin)
            }
            (Placement::Local, Some(organization)) => {
                if organization.is_empty()
                    || !organization
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    return Err(Error::AccountsUnavailable);
                }
                format!(
                    "{}/v1/workspaces/{organization}/inference/local/{operation}",
                    self.origin
                )
            }
        })
    }
    /// The workspace requests are made for: none on a cloud computer, whose
    /// grant names its owner.
    fn workspace(&self) -> Option<String> {
        match self.placement {
            Placement::Cloud => None,
            Placement::Local => self.credentials.workspace(),
        }
    }
    /// The inference token, bounded: a grant the server never answers ends
    /// the request with a readable timeout instead of a silent turn.
    async fn token(&self) -> Result<zeroize::Zeroizing<String>, Error> {
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(Error::Interrupted),
            token = tokio::time::timeout(TOKEN_WAIT, self.credentials.token()) => match token {
                Ok(token) => token.ok_or(Error::AccountsUnavailable),
                Err(_) => Err(Error::Model {
                    code: "managed_inference_token_timeout".into(),
                    status: None,
                }),
            },
        }
    }
    async fn inventory(&self, force: bool) -> Result<Vec<Model>, Error> {
        let token = self.token().await?;
        let workspace = self.workspace();
        let mut cached = self.cached.lock().await;
        if self.cancel.is_cancelled() {
            return Err(Error::Interrupted);
        }
        if !force
            && let Some(cached) = cached.as_ref()
            && cached.workspace == workspace
            && cached.at.elapsed() < Duration::from_secs(60)
        {
            return Ok(cached.models.clone());
        }
        let endpoint = self.endpoint("models", workspace.as_deref())?;
        let request = async {
            use futures::StreamExt;
            let response = self
                .http
                .get(&endpoint)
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
        let models = tokio::select! { biased; _=self.cancel.cancelled()=>return Err(Error::Interrupted), result=request=>result };
        let models = match (models, self.placement) {
            (Ok(models), _) => models,
            // The user's own computer lists no Unlimited models while the
            // server cannot say which (an older server without the local
            // routes, or a brief outage), and asks again a minute later
            // rather than on every list.
            (Err(_), Placement::Local) => vec![],
            (Err(error), Placement::Cloud) => return Err(error),
        };
        let models: Vec<Model> = match self.placement {
            Placement::Cloud => models,
            // Every row the local list carries is one the add-on covers; the
            // shared rule still drops a closed model a server listed.
            Placement::Local => models
                .into_iter()
                .filter(|m| {
                    model_offer::offered(
                        Placement::Local,
                        &format!("managed/{}", m.id),
                        true,
                        false,
                    )
                })
                .collect(),
        };
        *cached = Some(Cached {
            at: Instant::now(),
            workspace,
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
                unlimited: self.placement == Placement::Local,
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
            endpoint: self.endpoint("responses", self.workspace().as_deref())?,
            protocol: Protocol::Responses,
            subscription: false,
            authentication: Authentication::ManagedInference,
            betas: vec![],
            capabilities: Capabilities {
                images: model.images,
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
    /// Runs one managed request. One that fails before anything was shown is
    /// asked again by the broker's one rule ([`Retries`]): quickly after a
    /// transport failure (a computer's gateway socket can drop mid-request,
    /// and a first turn must not fail for it, INF-13), once after a stall
    /// (SILENT-5), and for minutes while the model is busy (INF-25). Each
    /// retry is a new request;
    /// the server reconciles and releases the one whose consumer went away
    /// (INF-2), and plan requests are never charged. Refusals are never
    /// retried, and nothing is replayed after text or thinking was shown.
    pub(super) async fn request(
        &self,
        connection_id: &str,
        mut input: zuse_harness::ModelInput,
        wire: &dyn crate::harness_models::Wire,
    ) -> Result<zuse_harness::ModelOutput, Error> {
        use crate::harness_models::AccountCredential;
        use std::sync::atomic::{AtomicBool, Ordering};
        use zuse_harness::broker::{Retries, observe_emission, reserve};
        let (model, credential) = self.credential(&input.model).await?;
        if credential.connection_id != connection_id {
            return Err(Error::AccountsUnavailable);
        }
        input.model = model;
        let emitted = Arc::new(AtomicBool::new(false));
        observe_emission(&mut input, &emitted);
        let first_index = input.retry_index;
        let mut retry = 0;
        let mut retries = Retries::default();
        let result = loop {
            let mut attempt = input.clone();
            attempt.retry_index = first_index + retry;
            let request = wire.request(
                attempt,
                AccountCredential {
                    connection_id: credential.connection_id.clone(),
                    provider: "managed".into(),
                    access_token: credential.access_token.clone(),
                    authorization_generation: credential.authorization_generation,
                    route: Some(credential.route.clone()),
                },
            );
            let result = tokio::select! { biased; _=self.cancel.cancelled()=>Err(Error::Interrupted), result=request=>result };
            let wait = match &result {
                Err(Error::Model { code, status })
                    if !emitted.load(Ordering::Acquire) && refusal(code).is_none() =>
                {
                    retries.next(code, *status)
                }
                _ => None,
            };
            let Some(wait) = wait else { break result };
            retry += 1;
            tracing::info!(
                computer = %self.computer,
                error = ?result.as_ref().err(),
                retry,
                wait = ?wait,
                "Managed inference request failed before any output; retrying"
            );
            tokio::select! {biased;
                _=self.cancel.cancelled()=>break Err(Error::Interrupted),
                paused=wait.pause(&input)=>paused?,
            }
            reserve(input.budget.as_ref()).await?;
        };
        // Do not persist broker health for managed credentials, and keep the
        // `managed_inference_` code so the subscription broker never retries
        // on top of the retries above.
        result.map_err(|error| match error {
            Error::Model { code, .. } => match refusal(&code) {
                Some(refused) => refused,
                None => Error::Model {
                    code: format!("managed_inference_{code}"),
                    status: None,
                },
            },
            error => error,
        })
    }
}

/// The longest a request waits for its inference token. The grant call has
/// its own ten-second budget; this also covers waiting behind another grant.
const TOKEN_WAIT: Duration = Duration::from_secs(30);

/// A refusal of a managed request: the server said no before generating
/// anything, so it is shown as is and never retried.
fn refusal(code: &str) -> Option<Error> {
    match code {
        // The credits provider refused the request; the chat says so
        // without the provider's details.
        zuse_protocol::cloud_catalog::INFERENCE_PAYMENT_REQUIRED => Some(Error::Tool(
            zuse_protocol::cloud_catalog::CREDITS_UNAVAILABLE_MESSAGE.into(),
        )),
        "cloud_usage_cap_reached" => Some(Error::paused(USAGE_CAP_REACHED)),
        "cloud_member_limit_reached" => Some(Error::paused(MEMBER_LIMIT_REACHED)),
        "inference_computer_spend_limit" => Some(Error::paused(COMPUTER_DAY_LIMIT)),
        "inference_owner_spend_limit" => Some(Error::paused(ACCOUNT_DAY_LIMIT)),
        "inference_upstream_quota" => Some(Error::paused(MODEL_DAY_LIMIT)),
        _ => None,
    }
}

/// The member's own session, for the Unlimited models of their own computer.
pub(crate) struct MemberSession(pub(crate) crate::account::Account);
#[async_trait::async_trait]
impl ManagedInferenceCredentials for MemberSession {
    async fn token(&self) -> Option<zeroize::Zeroizing<String>> {
        let credential = self.0.credential().await.ok()?;
        Some(zeroize::Zeroizing::new(credential.access_token))
    }
    fn workspace(&self) -> Option<String> {
        self.0.selected_workspace()
    }
}

/// Credit models and Cloud computers share the plan's allowance and cap.
pub(crate) const MEMBER_LIMIT_REACHED: &str = "You've used your monthly limit in this workspace, which covers Cloud computers and credit models. Ask a workspace admin to raise it.";
pub(crate) const USAGE_CAP_REACHED: &str = "Your Cloud plan's usage for this period is used up, including pay as you go up to your cap. Raise the cap in Settings → Billing to keep using credit models.";

/// Our own daily limits on credits, and the provider's on one model. They
/// open up again with time, so none of them is an overloaded model.
pub(crate) const COMPUTER_DAY_LIMIT: &str = "This cloud computer has used as many Zuse credits as it can in 24 hours. Pick a model from an account you connected to go on now, or start a new chat.";
pub(crate) const ACCOUNT_DAY_LIMIT: &str = "You've used as many Zuse credits as you can in 24 hours. Pick a model from an account you connected to go on now.";
pub(crate) const MODEL_DAY_LIMIT: &str =
    "This model is used up for today. Pick another model to go on now.";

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

    /// A member signed in to `workspace` (`None`: personal).
    struct MemberFixture(Option<&'static str>);
    #[async_trait::async_trait]
    impl ManagedInferenceCredentials for MemberFixture {
        async fn token(&self) -> Option<zeroize::Zeroizing<String>> {
            Some(zeroize::Zeroizing::new("member-session".into()))
        }
        fn workspace(&self) -> Option<String> {
            self.0.map(str::to_owned)
        }
    }

    async fn serve(router: Router) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        (origin, task)
    }

    fn row(id: &str) -> serde_json::Value {
        json!({"id": id, "label": id, "contextWindowTokens": 10000, "maxOutputTokens": 100,
            "reasoning": [], "inputMicrosPerMillion": 1, "outputMicrosPerMillion": 2})
    }

    #[tokio::test]
    async fn local_models_are_the_unlimited_ones_on_the_member_session() {
        let list = |headers: axum::http::HeaderMap| async move {
            assert_eq!(headers["authorization"], "Bearer member-session");
            // A closed model a server lists by mistake is still dropped.
            Json(json!({"data":[row("qwen4-35b-a3b"), row("claude-fixture")]}))
        };
        let router = Router::new()
            .route("/v1/inference/local/models", get(list))
            .route("/v1/workspaces/org_team/inference/local/models", get(list));
        let (origin, task) = serve(router).await;
        for workspace in [None, Some("org_team")] {
            let local = ManagedModels::local(
                origin.clone(),
                Arc::new(MemberFixture(workspace)),
                CancellationToken::new(),
            )
            .unwrap();
            let models = local.models(false).await;
            assert_eq!(
                models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
                vec!["managed/qwen4-35b-a3b"]
            );
            assert!(models.iter().all(|m| m.unlimited));
            let (slug, credential) = local.credential("managed/qwen4-35b-a3b").await.unwrap();
            assert_eq!(slug, "qwen4-35b-a3b");
            assert_eq!(credential.access_token, "member-session");
            assert_eq!(
                credential.route.endpoint,
                match workspace {
                    None => format!("{origin}/v1/inference/local/responses"),
                    Some(org) => format!("{origin}/v1/workspaces/{org}/inference/local/responses"),
                }
            );
            assert_eq!(
                credential.route.authentication,
                Authentication::ManagedInference
            );
            // A credit model the add-on does not cover is never runnable here.
            assert!(local.credential("managed/claude-fixture").await.is_err());
        }
        task.abort();
    }

    #[tokio::test]
    async fn an_older_server_without_local_routes_lists_no_unlimited_models() {
        // The current production server answers 404 for the local routes.
        let (origin, task) = serve(Router::new()).await;
        let local = ManagedModels::local(
            origin,
            Arc::new(MemberFixture(None)),
            CancellationToken::new(),
        )
        .unwrap();
        assert!(local.models(false).await.is_empty());
        assert!(local.credential("managed/qwen4-35b-a3b").await.is_err());
        task.abort();
    }

    #[tokio::test]
    async fn hosted_rows_are_never_marked_unlimited_by_the_device() {
        let router = Router::new().route(
            "/v1/inference/models",
            get(|| async { Json(json!({"data":[row("kimi-k3")]})) }),
        );
        let (origin, task) = serve(router).await;
        let hosted = ManagedModels::new(
            "computer".into(),
            origin,
            Arc::new(FixtureGrant),
            CancellationToken::new(),
        )
        .unwrap();
        let models = hosted.models(false).await;
        assert_eq!(models.len(), 1);
        assert!(!models[0].unlimited);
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
