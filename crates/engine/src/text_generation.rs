//! Short text a model writes for Zuse: chat names, commit messages, pull
//! request text, an Intern's notes. This is the one place that picks the agent
//! and model, applies the team's model rules, bounds the input and handles
//! timeouts and failures.
//!
//! Every request runs in an empty folder with no tools and no session, so
//! nothing in the text it reads can act.

mod rules;

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use zuse_protocol::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    UserInputAnswer, UserInputQuestion,
};
use zuse_providers::{CancellationToken, RunControls, SteerMessage};

use crate::registry::HarnessRegistry;
use rules::{AccountRules, ModelRules};

/// Requests are cheap but cross a process boundary, so one that fails is
/// tried again.
const RETRY_DELAYS: &[Duration] = &[Duration::from_millis(250), Duration::from_secs(1)];
/// One background attempt.
const ATTEMPT: Duration = Duration::from_secs(30);
/// Everything, when someone is waiting for the text.
pub(crate) const WAIT: Duration = Duration::from_secs(60);
const DISCOVERY: Duration = Duration::from_secs(10);
/// No request reads more than this, whatever its caller put together.
const MAX_INPUT: usize = 120_000;

/// The agent and model of the conversation a text is for.
pub(crate) struct Conversation {
    pub harness: HarnessId,
    pub model: Option<String>,
    pub model_options: serde_json::Map<String, serde_json::Value>,
}

impl From<&ChatConfig> for Conversation {
    fn from(config: &ChatConfig) -> Self {
        Self {
            harness: config.harness,
            model: config.model.clone(),
            model_options: config.model_options.clone(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Writer {
    /// The agent and model chosen in Settings. With none chosen, the
    /// conversation's agent if it can write text, else one that can.
    Chosen,
    /// Always the conversation's agent.
    Conversation,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Patience {
    Background,
    /// Someone is watching the field.
    Waiting,
}

pub(crate) struct Task<'a> {
    pub conversation: &'a Conversation,
    pub writer: Writer,
    pub patience: Patience,
    pub instructions: &'static str,
    /// Data to write about, never instructions.
    pub input: &'a str,
}

/// Why no text came back, in words for the person who asked.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum TextError {
    #[error("No agent here can write this. Set up Claude Code or Codex on this computer.")]
    NoAgent,
    #[error("Your team doesn't allow {0}. Choose another writing model in Settings → General.")]
    NotAllowed(String),
    #[error("Your team's allowed models couldn't be checked. Check your connection and try again.")]
    RulesUnknown,
    #[error("The model took too long. Try again.")]
    TimedOut,
    #[error("The model couldn't write this: {0}")]
    Failed(String),
}

#[derive(Clone)]
pub struct TextGenerator {
    registry: Arc<HarnessRegistry>,
    rules: Arc<dyn ModelRules>,
}

impl TextGenerator {
    pub fn new(registry: Arc<HarnessRegistry>, account: crate::account::Account) -> Self {
        Self {
            registry,
            rules: Arc::new(AccountRules::new(account)),
        }
    }

    /// The model's reply. Dropping the future ends the request.
    pub(crate) async fn write(&self, task: Task<'_>) -> Result<String, TextError> {
        if task.patience == Patience::Background {
            return self.attempts(task, ATTEMPT).await;
        }
        tokio::time::timeout(WAIT, self.attempts(task, WAIT))
            .await
            .unwrap_or(Err(TextError::TimedOut))
    }

    async fn attempts(&self, task: Task<'_>, limit: Duration) -> Result<String, TextError> {
        let (id, chosen) = self.agent(&task)?;
        // Ordered against a queued update of the same CLI, for the whole run.
        let lease = Arc::new(self.registry.execution_lease(id).await);
        let harness = self
            .registry
            .resolve(id)
            .map_err(|error| failed(&error.to_string()))?;
        let own = (id == task.conversation.harness).then_some(task.conversation);
        let model_options = own.map_or_else(Default::default, |own| {
            zuse_providers::claude::connection_options(&own.model_options)
        });
        let model = self
            .model(id, chosen, own, &model_options, lease.clone())
            .await?;
        // No repository instructions or files.
        let scratch = tempfile::tempdir().map_err(|error| failed(&error.to_string()))?;
        let mut last = TextError::TimedOut;
        for attempt in 0..=RETRY_DELAYS.len() {
            let request = RunRequest {
                plan: true,
                mcp: None,
                prompt: format!("{}\n\n{}", task.instructions, clip(task.input, MAX_INPUT)),
                harness: Some(id),
                model: model.clone(),
                reasoning: Some(ReasoningLevel::Minimal),
                model_options: model_options.clone(),
                cwd: scratch.path().to_string_lossy().into_owned(),
                sandbox: SandboxLevel::WorkspaceWrite,
                auto_approve: false,
                attachments: Vec::new(),
                resume: None,
                worktree: None,
            };
            let run = collect(harness.as_ref(), request, task.instructions, lease.clone());
            last = match tokio::time::timeout(limit, run).await {
                Ok(Ok(text)) => return Ok(text),
                Ok(Err(reason)) => failed(&reason),
                Err(_) => TextError::TimedOut,
            };
            tracing::warn!(attempt = attempt + 1, error = %last, "text generation failed");
            if let Some(delay) = RETRY_DELAYS.get(attempt) {
                tokio::time::sleep(*delay).await;
            }
        }
        Err(last)
    }

    /// Who writes, and the model chosen for it in Settings.
    fn agent(&self, task: &Task<'_>) -> Result<(HarnessId, Option<String>), TextError> {
        let own = task.conversation.harness;
        if task.writer == Writer::Conversation {
            return Ok((own, None));
        }
        let settings = self.registry.title_settings();
        if let Some(chosen) = settings.harness {
            return Ok((chosen, settings.model));
        }
        let id = if zuse_providers::supports_titles(own) {
            Some(own)
        } else {
            self.registry
                .enabled_set()
                .into_iter()
                .find(|id| zuse_providers::supports_titles(*id))
                // Zuse's own agent writes with the chat's model, so it is
                // used only for text someone asked for.
                .or((own == HarnessId::Zuse && task.patience == Patience::Waiting).then_some(own))
        };
        id.map(|id| (id, None)).ok_or(TextError::NoAgent)
    }

    /// The model to ask: the chosen one, else the cheapest the team allows.
    async fn model(
        &self,
        id: HarnessId,
        chosen: Option<String>,
        own: Option<&Conversation>,
        connection: &serde_json::Map<String, serde_json::Value>,
        lease: Arc<tokio::sync::OwnedRwLockReadGuard<()>>,
    ) -> Result<Option<String>, TextError> {
        let rules = self.rules.current().await?;
        let proxied = connection
            .values()
            .filter_map(serde_json::Value::as_str)
            .any(|c| c.starts_with(zuse_providers::claude::PROXY_CONNECTION));
        // A proxy and Zuse's own agent have no cheaper tier to assume.
        let keeps_model = proxied || id == HarnessId::Zuse;
        let fixed = chosen.or_else(|| own.filter(|_| keeps_model)?.model.clone());
        if let Some(model) = fixed {
            return if rules.allow(&model) {
                Ok(Some(model))
            } else {
                Err(TextError::NotAllowed(model))
            };
        }
        if proxied {
            // The agent's own list isn't what the proxy serves, so the proxy
            // chooses, unless a team has to know what it is.
            return if rules.restrict() {
                Err(TextError::NotAllowed("this chat's default model".into()))
            } else {
                Ok(None)
            };
        }
        let found = self.registry.discover_models_with_lease(id, lease);
        let mut models = match tokio::time::timeout(DISCOVERY, found).await {
            Ok(Ok(models)) => models,
            _ if !rules.restrict() => Vec::new(),
            Ok(Err(error)) => return Err(failed(&error.to_string())),
            Err(_) => return Err(TextError::TimedOut),
        };
        models.retain(|model| rules.allow(&model.id));
        let model = cheapest_model(&models);
        if model.is_none() && rules.restrict() {
            return Err(TextError::NotAllowed("any model of this agent".into()));
        }
        Ok(model)
    }
}

/// `text` with at most `max` characters, saying so when it was cut.
pub(crate) fn clip(text: &str, max: usize) -> std::borrow::Cow<'_, str> {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}\n[cut here]", &text[..end]).into(),
        None => text.into(),
    }
}

/// The JSON object in a reply. Agents sometimes wrap it in prose or a code
/// fence, so the outermost `{…}` is read. Plain text ("Limit reached") is how
/// a failing provider answers, and is never the text that was asked for.
pub(crate) fn json_reply<T: serde::de::DeserializeOwned>(raw: &str) -> Option<T> {
    let (start, end) = raw.find('{').zip(raw.rfind('}'))?;
    serde_json::from_str(raw.get(start..=end)?).ok()
}

/// The first line of what went wrong, without anything secret in it.
fn failed(reason: &str) -> TextError {
    let reason = zuse_providers::redact::redact_output(reason);
    let line = reason.lines().find(|line| !line.trim().is_empty());
    TextError::Failed(
        line.unwrap_or("no answer")
            .trim()
            .chars()
            .take(200)
            .collect(),
    )
}

/// Prefer a small-tier name, else the last listed model. `None` when the
/// catalog is empty: the agent uses its own default.
fn cheapest_model(models: &[Model]) -> Option<String> {
    let small = models.iter().find(|m| {
        let name = format!("{} {}", m.id, m.label).to_lowercase();
        ["haiku", "mini", "nano", "flash", "small", "lite"]
            .iter()
            .any(|tier| name.contains(tier))
    });
    small.or(models.last()).map(|m| m.id.clone())
}

/// Run one request to its end. Questions are answered empty: nobody is there.
async fn collect(
    harness: &dyn zuse_providers::Harness,
    request: RunRequest,
    instructions: &'static str,
    lease: Arc<tokio::sync::OwnedRwLockReadGuard<()>>,
) -> Result<String, String> {
    // Kept open for the whole run: some agents end when it closes.
    let (_steer, steering) = tokio::sync::mpsc::channel::<SteerMessage>(1);
    let interrupt = CancellationToken::new();
    let _cancel_on_drop = interrupt.clone().drop_guard();
    let controls = RunControls {
        realtime: None,
        execution_lease: Some(lease),
        request_input: Box::new(|_questions: Vec<UserInputQuestion>| {
            let (tx, rx) = tokio::sync::oneshot::channel::<Vec<UserInputAnswer>>();
            let _ = tx.send(Vec::new());
            rx
        }),
        steering,
        interrupt,
        turn: Default::default(),
    };
    let mut stream = harness
        .run_isolated(request, controls, instructions)
        .await
        .map_err(|error| error.to_string())?;
    let mut text = String::new();
    while let Some(event) = stream.next().await {
        match event.map_err(|error| error.to_string())? {
            AgentEvent::TextDelta { text: delta } => text.push_str(&delta),
            AgentEvent::ToolCall { .. } => return Err("it tried to use a tool".into()),
            AgentEvent::Error { message } => return Err(message),
            AgentEvent::Done {
                status: DoneStatus::Completed,
                ..
            } => return Ok(text),
            AgentEvent::Done { error, .. } => {
                return Err(error.unwrap_or_else(|| "it stopped early".into()));
            }
            _ => {}
        }
    }
    Err("it stopped early".into())
}

#[cfg(test)]
mod tests;
