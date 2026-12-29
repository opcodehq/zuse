//! Settings → Diagnostics.
use super::*;
use crate::doctor;
use crate::running::Monitor;
use futures::FutureExt as _;
use zuse_i18n::{Locale, Localizer};
use zuse_protocol::running::{RunError, StopRequest};

/// How far back failed runs are shown, and how many of them.
const ERRORS_BACK: chrono::Duration = chrono::Duration::hours(24);
const ERRORS_SHOWN: usize = 10;

#[derive(Deserialize)]
struct ExamineParams {
    /// A language a newer app speaks and this engine doesn't is English.
    #[serde(default)]
    language: serde_json::Value,
}

impl EngineRpc {
    fn monitor(&self) -> Monitor {
        Monitor {
            sessions: self.sessions.clone(),
            docs: self.doc_host.clone(),
            terminals: self.terminals.clone(),
            workspace: self.workspace.clone(),
            registry: self.registry.clone(),
            previews: self.previews.clone(),
        }
    }

    pub(super) async fn running_now(&self) -> Result<RpcReply, RpcError> {
        RpcReply::value(
            &self
                .monitor()
                .now()
                .await
                .map_err(|error| RpcError::Failed(error.to_string()))?,
        )
    }

    pub(super) async fn stop_running(&self, request: StopRequest) -> Result<RpcReply, RpcError> {
        let stopped = self.monitor().stop(&request.id, request.confirmed).await;
        RpcReply::value(&stopped.map_err(|error| RpcError::Failed(error.to_string()))?)
    }

    pub(super) async fn recent_errors(&self) -> Result<RpcReply, RpcError> {
        let sessions = self.sessions.clone();
        let since = chrono::Utc::now() - ERRORS_BACK;
        let failures = tokio::task::spawn_blocking(move || sessions.failures(since, ERRORS_SHOWN))
            .await
            .map_err(|error| RpcError::Failed(error.to_string()))?
            .map_err(|error| RpcError::Failed(error.to_string()))?;
        let monitor = self.monitor();
        let errors: Vec<_> = failures
            .into_iter()
            // A deleted chat's errors went with it.
            .filter_map(|failure| {
                Some(RunError {
                    at: failure.at,
                    chat: monitor.chat(&failure.chat)?,
                    message: crate::running::plain_error(&failure.message),
                })
            })
            .collect();
        RpcReply::value(&errors)
    }

    /// The checks of `zuse doctor`, by the engine they are about.
    pub(super) async fn examine(&self, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        let params: ExamineParams = parse_params(params)?;
        let language: Locale = serde_json::from_value(params.language).unwrap_or_default();
        let client = zuse_rpc::memory_client(std::sync::Arc::new(self.clone()));
        let subject = doctor::Subject {
            data_dir: self.repos.data_dir().to_path_buf(),
            edge_url: self
                .updater
                .as_ref()
                .map_or(zuse_update::LOCAL_EDGE_URL, |updater| updater.edge_url())
                .to_owned(),
            engine: futures::future::ready(doctor::Engine::Answers(client.into())).boxed(),
        };
        RpcReply::value(&doctor::examine(subject, &Localizer::new(language)).await)
    }
}
