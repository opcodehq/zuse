//! Application session adapter for the owned Zuse kernel.
mod events;
mod host;
mod image_snapshots;
mod pr_review;
mod runtime;
use crate::harness_models::{HarnessModel, HarnessModels};
use async_trait::async_trait;
use futures::stream::BoxStream;
use std::{path::PathBuf, sync::Arc};
use tokio_util::sync::CancellationToken;
use zuse_harness::{
    Error, Message, ModelInput, ModelOutput, Options, RequestBudget, RequestPurpose, Role,
};
use zuse_protocol::{AgentEvent, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode};
use zuse_providers::{Harness, HarnessError, ModelCatalog, RunControls, RunIdentity};

#[async_trait]
trait Models: Send + Sync {
    async fn inventory(
        &self,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<Vec<HarnessModel>, Error>;
    async fn request(&self, input: ModelInput) -> Result<ModelOutput, Error>;
    fn remove_root(&self, root: &str);
    fn supports_managed_inference(&self) -> bool {
        false
    }
    /// Why the model list of `model`'s provider last failed to load.
    fn catalog_failure(&self, _model: &str) -> Option<String> {
        None
    }
}
#[async_trait]
impl Models for HarnessModels {
    async fn inventory(
        &self,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<Vec<HarnessModel>, Error> {
        self.models(force, cancel).await
    }
    async fn request(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        self.request(input).await
    }
    fn remove_root(&self, root: &str) {
        self.remove_root(root);
    }
    fn supports_managed_inference(&self) -> bool {
        self.supports_managed_inference()
    }
    fn catalog_failure(&self, model: &str) -> Option<String> {
        self.catalog_failure(model)
    }
}
/// An isolated request spends nothing from a conversation's turn budget.
struct OneRequest;
#[async_trait]
impl RequestBudget for OneRequest {
    async fn reserve(&self) -> Result<(), Error> {
        Ok(())
    }
}
#[derive(Clone)]
pub(crate) struct NativeHarness {
    profile: PathBuf,
    device_id: String,
    models: Arc<dyn Models>,
    command_host: PathBuf,
    uploads: crate::Uploads,
    extensions: Arc<zuse_harness_extensions::Registry>,
    scheduling: zuse_harness::settings::Scheduling,
    /// Says which folders a run reaches beside its checkout.
    interns: Option<crate::interns::Interns>,
}
/// A credit model was asked for but Zuse credits could not be reached.
const CREDITS_UNREACHABLE: &str =
    "Zuse credits could not be reached from this computer. Send the message again in a moment.";
fn failure(error: impl std::fmt::Display) -> HarnessError {
    HarnessError::Protocol(error.to_string())
}
/// The recorded reason of a list whose sign-in the provider refused.
const REAUTHORIZE: &str = "model_reauthorization_required";
/// Why a chosen model is missing, in the words the user acts on: its
/// provider refused the sign-in, no sign-in for that provider reached this
/// computer, or the list loaded without it.
fn missing_model(model: &str, inventory: &[HarnessModel], loading: Option<String>) -> HarnessError {
    let provider = model.split_once('/').map_or("", |(provider, _)| provider);
    let name = match provider {
        "chatgpt" => "ChatGPT",
        "supergrok" => "SuperGrok",
        _ => "",
    };
    if !name.is_empty() && loading.is_some_and(|reason| reason.contains(REAUTHORIZE)) {
        return failure(format!(
            "Your {name} sign-in needs to be reconnected. Reconnect {name} in Settings, then send the message again."
        ));
    }
    if !name.is_empty()
        && !inventory
            .iter()
            .any(|m| m.id.starts_with(&format!("{provider}/")))
    {
        return failure(format!(
            "No {name} sign-in reached this computer, so its models can't run. Reconnect {name}, then send the message again."
        ));
    }
    failure("This model is unavailable. Choose a model from the current catalog.")
}
/// How many models each source contributed (`chatgpt=12 managed=4`): enough
/// to tell a missing connection from a missing model, without listing ids.
fn summary(inventory: &[HarnessModel]) -> String {
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    for model in inventory {
        let source = model.id.split_once('/').map_or("", |(source, _)| source);
        *counts.entry(source).or_default() += 1;
    }
    counts
        .into_iter()
        .map(|(source, count)| format!("{source}={count}"))
        .collect::<Vec<_>>()
        .join(" ")
}
const REASONING: &[ReasoningLevel] = &[
    ReasoningLevel::Low,
    ReasoningLevel::Medium,
    ReasoningLevel::High,
];
impl NativeHarness {
    pub fn new(
        profile: PathBuf,
        device_id: String,
        models: HarnessModels,
        uploads: crate::Uploads,
        interns: crate::interns::Interns,
    ) -> Result<Self, HarnessError> {
        let extensions = zuse_harness_extensions::Registry::load(&profile).map_err(failure)?;
        let scheduling = zuse_harness::settings::Scheduling::load(&profile).map_err(failure)?;
        Ok(Self {
            profile,
            extensions,
            scheduling,
            device_id,
            models: Arc::new(models),
            command_host: std::env::current_exe()?,
            uploads,
            interns: Some(interns),
        })
    }
    /// The model list, or, when no list could be read at all, why the
    /// picked model's provider failed to list (its sign-in refused, its
    /// list unreachable) rather than a bare inventory code.
    async fn read_inventory(
        &self,
        force: bool,
        request: &RunRequest,
        cancel: &CancellationToken,
    ) -> Result<Vec<HarnessModel>, HarnessError> {
        match self.models.inventory(force, cancel).await {
            Ok(inventory) => Ok(inventory),
            Err(error)
                if !matches!(error, crate::harness_models::Error::Interrupted)
                    && self.list_unread(request) =>
            {
                Ok(vec![])
            }
            Err(error) => Err(match request.model.as_deref() {
                Some(model) => match self.models.catalog_failure(model) {
                    Some(reason) => missing_model(model, &[], Some(reason)),
                    None => failure(error),
                },
                None => failure(error),
            }),
        }
    }
    /// The chosen model's provider did not answer with its list. That says
    /// nothing about the model, so the turn runs and the provider decides. A
    /// sign-in the provider refused is not this: only the person can fix it.
    fn list_unread(&self, request: &RunRequest) -> bool {
        request
            .model
            .as_deref()
            .and_then(|model| self.models.catalog_failure(model))
            .is_some_and(|reason| !reason.contains(REAUTHORIZE))
    }
    async fn options(
        &self,
        request: &RunRequest,
        cancel: &CancellationToken,
    ) -> Result<Options, HarnessError> {
        if request
            .model
            .as_deref()
            .is_some_and(|model| model.starts_with("managed/"))
            && !self.models.supports_managed_inference()
        {
            return Err(failure(crate::harness_models::CLOUD_INFERENCE_REQUIRED));
        }
        let mut inventory = self.read_inventory(false, request, cancel).await?;
        // A list read before this computer's sign-ins were in place, or one
        // with a connection whose fetch failed, can lack a model the user
        // just picked. Read it fresh once before refusing the turn.
        if let Some(id) = request.model.as_deref()
            && !inventory.iter().any(|model| model.id == id)
        {
            let stale = summary(&inventory);
            inventory = self.read_inventory(true, request, cancel).await?;
            tracing::warn!(
                model = id,
                found = inventory.iter().any(|model| model.id == id),
                before = %stale,
                after = %summary(&inventory),
                "Model missing from the cached inventory; read it again"
            );
        }
        let listed = match &request.model {
            Some(id) => inventory.iter().find(|model| &model.id == id),
            // Credits are spent only on a model the user picked.
            None => inventory.iter().find(|model| {
                !model.id.starts_with("managed/") && !model.id.starts_with("local/claude/")
            }),
        };
        let chosen = match (listed, request.model.as_deref()) {
            (Some(model), _) => Some(model.id.as_str()),
            (None, Some(id)) if self.list_unread(request) => {
                tracing::warn!(
                    model = id,
                    "Model list unread; running the chosen model without its limits"
                );
                Some(id)
            }
            (None, _) => None,
        };
        let chosen = chosen.ok_or_else(|| {
            let credits = request
                .model
                .as_deref()
                .is_some_and(|model| model.starts_with("managed/"));
            if request.model.is_none() && !inventory.is_empty() {
                failure("Choose a model. Models billed to your Zuse cloud credits are never picked automatically.")
            } else if credits && !inventory.iter().any(|model| model.id.starts_with("managed/")) {
                // The credit catalog could not be read (it is fetched per
                // turn), which is not the same as the model being withdrawn.
                failure(CREDITS_UNREACHABLE)
            } else if let Some(model) = request.model.as_deref() {
                missing_model(model, &inventory, self.models.catalog_failure(model))
            } else {
                failure("This model is unavailable. Choose a model from the current catalog.")
            }
        })?;
        let mut options = Options::new(chosen);
        self.scheduling.apply(&mut options).map_err(failure)?;
        options.reasoning = request
            .reasoning
            .and_then(|r| serde_json::to_value(r).ok())
            .and_then(|v| v.as_str().map(str::to_owned));
        // The list only supplies limits; without it the model's defaults hold.
        if let Some(model) = listed {
            if let Some(window) = model.context_window_tokens {
                options.window_tokens = window;
            }
            options.compact_tokens = model.auto_compact_token_limit;
            if let Some(percent) = model.effective_context_window_percent {
                options.effective_window_percent = percent;
            }
        }
        Ok(options)
    }
}
#[async_trait]
impl Harness for NativeHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Zuse
    }
    fn display_name(&self) -> &str {
        "Zuse"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        REASONING
    }
    fn deterministic_turn_end(&self) -> bool {
        true
    }
    fn stops_turn_in_place(&self) -> bool {
        true
    }
    fn same_runtime(&self, live: &RunRequest, next: &RunRequest) -> bool {
        live.cwd == next.cwd
            && live.model == next.model
            && live.reasoning == next.reasoning
            && live.model_options == next.model_options
            && live.sandbox == next.sandbox
            && live.auto_approve == next.auto_approve
    }
    fn reconfigures_in_place(&self, live: &RunRequest, next: &RunRequest) -> bool {
        live.cwd == next.cwd && live.mcp == next.mcp
    }
    async fn commands(&self) -> Result<Vec<zuse_protocol::SlashCommand>, HarnessError> {
        Ok(vec![zuse_protocol::SlashCommand {
            name: "compact".into(),
            description: "Compact this conversation's context".into(),
            input_hint: None,
        }])
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(self.model_catalog(false).await?.models)
    }
    async fn model_catalog(&self, force: bool) -> Result<ModelCatalog, HarnessError> {
        let models = self
            .models
            .inventory(force, &CancellationToken::new())
            .await
            .map_err(failure)?;
        Ok(ModelCatalog {
            source: "live",
            models: models
                .into_iter()
                .filter(|model| !model.id.starts_with("local/claude/"))
                .map(|model| Model {
                    id: model.id,
                    label: model.label,
                    description: model.description,
                    reasoning_levels: model.reasoning_levels.unwrap_or_else(|| REASONING.to_vec()),
                    options: vec![],
                    unlimited: model.unlimited,
                })
                .collect(),
        })
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        runtime::start(self.clone(), request, controls, None).await
    }
    /// One request to the chat's own model with no tools, so nothing in the
    /// text it reads can act.
    async fn run_isolated(
        &self,
        request: RunRequest,
        controls: RunControls,
        instructions: &'static str,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let cancel = controls.interrupt.child_token();
        let options = self.options(&request, &cancel).await?;
        // The least thinking this model offers; a level it does not know
        // fails the request.
        let levels = self
            .models
            .inventory(false, &cancel)
            .await
            .map_err(failure)?
            .into_iter()
            .find(|model| model.id == options.model)
            .and_then(|model| model.reasoning_levels)
            .unwrap_or_else(|| REASONING.to_vec());
        let reasoning = levels
            .into_iter()
            .min()
            .and_then(|level| serde_json::to_value(level).ok())
            .and_then(|level| level.as_str().map(str::to_owned));
        let root = format!("isolated:{}", uuid::Uuid::new_v4());
        let output = self
            .models
            .request(ModelInput {
                root_id: root.clone(),
                agent_id: root.clone(),
                model: options.model,
                reasoning,
                messages: Arc::new(vec![
                    Message::text(Role::System, instructions),
                    Message::text(Role::User, request.prompt),
                ]),
                tools: Arc::new(Default::default()),
                purpose: RequestPurpose::Summary,
                retry_index: 0,
                cancel,
                text: Arc::new(|_| {}),
                thinking: Arc::new(|_| {}),
                busy: Arc::new(|| {}),
                budget: Arc::new(OneRequest),
                report: Arc::new(|_| {}),
            })
            .await;
        self.models.remove_root(&root);
        let text = output.map_err(failure)?.text;
        if text.trim().is_empty() {
            return Err(failure(Error::unanswered()));
        }
        Ok(Box::pin(futures::stream::iter([
            Ok(AgentEvent::TextDelta { text }),
            Ok(AgentEvent::Done {
                status: zuse_protocol::DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            }),
        ])))
    }
    async fn run_delivery(
        &self,
        request: RunRequest,
        controls: RunControls,
        identity: RunIdentity,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        runtime::start(self.clone(), request, controls, Some(identity)).await
    }
}

#[cfg(test)]
mod tests;
