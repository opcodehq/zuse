//! Automatic session titles from the first user prompt. Device preferences select
//! the harness and model; restricted title drivers run outside the repository.
//! Only a parsed JSON naming reply counts: a failing provider answers in plain
//! text ("Limit reached"), which must never become a name. The prompt's first
//! words are the fallback, and only on the completed-turn retry. A user
//! rename always wins.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures::StreamExt;

use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    UserInputAnswer, UserInputQuestion,
};
use zuse_providers::{CancellationToken, RunControls, SteerMessage};

use crate::EngineError;
use crate::registry::HarnessRegistry;
use crate::repos::Repos;
use crate::workspace_host::WorkspaceHost;

/// Throwaway title runs are cheap but still cross a process boundary — retry a
/// couple of times with a short backoff before falling back (zuse's ladder).
const RETRY_DELAYS_MS: &[u64] = &[250, 1_000];

struct Inner {
    workspace: WorkspaceHost,
    registry: Arc<HarnessRegistry>,
    repos: Repos,
    checkouts: Arc<tokio::sync::RwLock<()>>,
    /// Chats being named, each with whether a completed-turn retry arrived
    /// meanwhile (it runs, with the fallback, once the current run ends).
    in_flight: Mutex<HashMap<String, Option<(HarnessId, RunRequest)>>>,
}

/// What asked for a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleTrigger {
    /// The first turn started: name it from the model's reply alone, so an
    /// unusable reply leaves the chat for the completed-turn retry.
    TurnStarted,
    /// A turn completed: retry, falling back to the prompt's first words.
    TurnCompleted,
}

impl TitleTrigger {
    fn fallback(self) -> bool {
        self == Self::TurnCompleted
    }
}

/// A model's naming reply.
#[derive(Debug, Default, PartialEq, Eq)]
struct NamingReply {
    title: String,
    branch: String,
}

#[derive(Clone)]
pub struct TitleGenerator {
    inner: Arc<Inner>,
}

impl TitleGenerator {
    /// `checkouts` is what archiving locks while it takes a worktree down.
    pub(crate) fn new(
        workspace: WorkspaceHost,
        registry: Arc<HarnessRegistry>,
        repos: Repos,
        checkouts: Arc<tokio::sync::RwLock<()>>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                workspace,
                registry,
                repos,
                checkouts,
                in_flight: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Fire-and-forget: title `chat_id` if it's still untitled. Called when
    /// a turn starts and again when one completes; runs detached so it never
    /// delays anything.
    pub fn maybe_generate(
        &self,
        chat_id: &str,
        harness: HarnessId,
        turn: &RunRequest,
        trigger: TitleTrigger,
    ) {
        {
            let mut in_flight = self
                .inner
                .in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(retry) = in_flight.get_mut(chat_id) {
                if trigger.fallback() {
                    *retry = Some((harness, turn.clone()));
                }
                return;
            }
            in_flight.insert(chat_id.to_string(), None);
        }
        let this = self.clone();
        let chat_id = chat_id.to_string();
        let (mut harness, mut turn) = (harness, turn.clone());
        tokio::spawn(async move {
            let mut fallback = trigger.fallback();
            loop {
                if let Err(err) = this.generate(&chat_id, harness, &turn, fallback).await {
                    tracing::debug!(chat = %chat_id, error = %err, "chat auto-titling skipped");
                }
                let mut in_flight = this
                    .inner
                    .in_flight
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                // A completed turn arrived while a launch-time run was live:
                // retry now with the fallback (a no-op once the chat is named).
                if !fallback && let Some(retry) = in_flight.get_mut(&chat_id).and_then(Option::take)
                {
                    (harness, turn) = retry;
                    fallback = true;
                    continue;
                }
                in_flight.remove(&chat_id);
                break;
            }
        });
    }

    async fn generate(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        turn: &RunRequest,
        fallback: bool,
    ) -> Result<(), EngineError> {
        let chat = self
            .inner
            .workspace
            .chat(chat_id)?
            .ok_or_else(|| EngineError::Other("chat has no workspace row".into()))?;
        if !needs_title(chat.title.as_deref()) {
            return Ok(()); // already named
        }

        // A delegated thread is named for its task, not for the header
        // that tells its agent where the task came from.
        let task =
            zuse_protocol::presentation::intern_threads::without_delegation_header(&turn.prompt);
        let reply = if let Some(direct) = direct_title_from_prompt(task) {
            NamingReply {
                title: direct,
                branch: String::new(),
            }
        } else {
            match self.run_title_model(harness_id, turn).await {
                Some(reply) => reply,
                // A completed turn still names the chat from its request.
                None if fallback => NamingReply {
                    title: first_words(task),
                    branch: String::new(),
                },
                None => return Ok(()),
            }
        };
        let title = reply.title;
        if !usable_automatic_title(&title) {
            return Ok(());
        }
        let branch_name = if reply.branch.is_empty() {
            &title
        } else {
            &reply.branch
        };

        // While a branch is renamed its worktree has no commit for a moment,
        // and archiving it would fail.
        let _checkout = self.inner.checkouts.read().await;
        // Re-read after the model call: a user may have named the chat or checked
        // out another branch while the throwaway generation was live.
        let original_title = chat.title.clone();
        let latest = self.inner.workspace.chat(chat_id)?.unwrap_or(chat);
        if !can_apply_title(original_title.as_deref(), latest.title.as_deref()) {
            return Ok(());
        }

        // Rename the worktree branch when the chat still sits on its original
        // zuse/<name> branch (guards live inside rename_worktree_branch).
        if let (Some(chat_cwd), Some(branch)) = (&latest.cwd, &latest.branch)
            && original_title
                .as_deref()
                .is_none_or(|title| title.trim().is_empty())
            && branch.starts_with("zuse/")
        {
            match self
                .inner
                .repos
                .rename_worktree_branch(std::path::Path::new(chat_cwd), branch, branch_name)
                .await
            {
                Ok(renamed) if &renamed != branch => {
                    if let Err(err) = self.inner.workspace.set_chat_branch(chat_id, &renamed) {
                        tracing::warn!(chat = %chat_id, error = %err, "chat branch update failed");
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(chat = %chat_id, error = %err, "automatic worktree branch rename failed");
                }
            }
        }

        self.inner.workspace.rename_chat(chat_id, &title)?;
        tracing::info!(chat = %chat_id, title = %title, "chat auto-titled");
        Ok(())
    }

    /// One-shot titling run: collect TextDeltas until Done; retries on
    /// failure or an unusable reply.
    async fn run_title_model(
        &self,
        turn_harness: HarnessId,
        turn: &RunRequest,
    ) -> Option<NamingReply> {
        let settings = self.inner.registry.title_settings();
        let enabled = self.inner.registry.enabled_set();
        let harness_id = settings.harness.or_else(|| {
            if zuse_providers::supports_titles(turn_harness) {
                Some(turn_harness)
            } else {
                enabled
                    .iter()
                    .copied()
                    .find(|id| zuse_providers::supports_titles(*id))
            }
        })?;
        if !zuse_providers::supports_titles(harness_id) {
            return None;
        }
        let own = (harness_id == turn_harness).then_some(turn);
        let raw = run_isolated(
            &self.inner.registry,
            harness_id,
            own,
            settings.model,
            zuse_providers::TITLE_INSTRUCTIONS,
            &format!(
                "Session request (JSON string):\n{}",
                serde_json::to_string(
                    zuse_protocol::presentation::intern_threads::without_delegation_header(
                        &turn.prompt
                    )
                )
                .ok()?
            ),
        )
        .await?;
        // The model answered cleanly without JSON (e.g. quota text or a fixed
        // reply): retrying immediately just burns tokens.
        let reply = parse_naming_reply(&raw);
        if reply.is_none() {
            tracing::debug!("automatic chat title reply was not a naming object");
        }
        reply
    }
}

/// One throwaway answer from `harness_id`: no tools, no repository, no session.
/// `own` is a turn of the conversation it is for, when that runs on the same
/// harness: its connection is kept. `model` defaults to the cheapest one.
/// Retries a run that fails; `None` once every attempt did.
pub(crate) async fn run_isolated(
    registry: &HarnessRegistry,
    harness_id: HarnessId,
    own: Option<&RunRequest>,
    model: Option<String>,
    instructions: &'static str,
    input: &str,
) -> Option<String> {
    // Order this entire isolated subprocess against a queued update for
    // the same CLI. The fair registry gate prevents late work from
    // jumping ahead of an accepted writer.
    let execution_lease = Arc::new(registry.execution_lease(harness_id).await);
    // No repository instructions, files, or active coding-session context.
    let scratch = tempfile::tempdir().ok()?;
    let harness = match registry.resolve(harness_id) {
        Ok(harness) => harness,
        Err(err) => {
            tracing::debug!(error = %err, "harness for an isolated run unavailable");
            return None;
        }
    };
    let model_options = own.map_or_else(Default::default, |turn| {
        zuse_providers::claude::connection_options(&turn.model_options)
    });
    let proxied = model_options
        .values()
        .filter_map(serde_json::Value::as_str)
        .any(|c| c.starts_with(zuse_providers::claude::PROXY_CONNECTION));
    let model = match model {
        Some(model) => Some(model),
        None if proxied => own.and_then(|turn| turn.model.clone()),
        None => cheapest_model(
            &tokio::time::timeout(
                std::time::Duration::from_secs(10),
                registry.discover_models_with_lease(harness_id, execution_lease.clone()),
            )
            .await
            .ok()?
            .unwrap_or_default(),
        ),
    };
    for attempt in 0..=RETRY_DELAYS_MS.len() {
        let request = RunRequest {
            plan: true,
            mcp: None,
            prompt: format!("{instructions}\n\n{input}"),
            harness: Some(harness_id),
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
        match tokio::time::timeout(
            std::time::Duration::from_secs(30),
            collect_text(
                harness.as_ref(),
                request,
                instructions,
                Some(execution_lease.clone()),
            ),
        )
        .await
        .unwrap_or_else(|_| Err(EngineError::Other("isolated run timed out".into())))
        {
            Ok(raw) => return Some(raw),
            Err(err) => {
                tracing::warn!(attempt = attempt + 1, error = %err,
                    "isolated model run failed");
            }
        }
        if let Some(delay) = RETRY_DELAYS_MS.get(attempt) {
            tokio::time::sleep(std::time::Duration::from_millis(*delay)).await;
        }
    }
    None
}

/// The cheapest model a harness offers (zuse's `cheapestModel` heuristic):
/// prefer a small-tier name (haiku/mini/nano/flash/small/lite), else the last
/// listed model; `None` when the catalog is empty (harness picks its default).
fn cheapest_model(models: &[Model]) -> Option<String> {
    if models.is_empty() {
        return None;
    }
    let small = models.iter().find(|m| {
        let haystack = format!("{} {}", m.id, m.label).to_lowercase();
        ["haiku", "mini", "nano", "flash", "small", "lite"]
            .iter()
            .any(|tier| haystack.contains(tier))
    });
    small.or(models.last()).map(|m| m.id.clone())
}

/// The naming object in a reply. Agents sometimes wrap it in prose or a code
/// fence, so the outermost `{…}` is parsed; anything else (plain text, an
/// empty title) is unusable.
fn parse_naming_reply(raw: &str) -> Option<NamingReply> {
    #[derive(serde::Deserialize)]
    struct Reply {
        #[serde(default)]
        title: Option<serde_json::Value>,
        #[serde(default)]
        branch: Option<serde_json::Value>,
    }
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    let reply: Reply = serde_json::from_str(raw.get(start..=end)?).ok()?;
    let text = |value: Option<serde_json::Value>| {
        value
            .as_ref()
            .and_then(serde_json::Value::as_str)
            .map(clean_title)
            .unwrap_or_default()
    };
    let title = text(reply.title);
    usable_automatic_title(&title).then(|| NamingReply {
        title,
        branch: text(reply.branch),
    })
}

fn usable_automatic_title(title: &str) -> bool {
    title
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .count()
        == 2
}

fn needs_title(title: Option<&str>) -> bool {
    title.is_none_or(|title| title.trim().is_empty() || title.trim().eq_ignore_ascii_case("k"))
}

fn can_apply_title(original: Option<&str>, current: Option<&str>) -> bool {
    original == current && needs_title(current)
}

/// The request's first words: the completed-turn fallback name. Chips read
/// as their labels, never as link markup.
fn first_words(prompt: &str) -> String {
    zuse_protocol::file_mentions::mention_display_text(prompt)
        .split_whitespace()
        .take(7)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(48)
        .collect()
}

/// First line, stripped of quote/heading dressing, capped at 60 chars.
fn clean_title(raw: &str) -> String {
    let first = raw.trim().lines().next().unwrap_or("");
    first
        .trim_start_matches(['"', '\'', '#', ' ', '\t'])
        .trim_end_matches(['"', '\'', ' ', '\t'])
        .chars()
        .take(60)
        .collect()
}

/// Drive one isolated run through the harness: no steering, questions resolved
/// empty immediately (it must never block on input).
async fn collect_text(
    harness: &dyn zuse_providers::Harness,
    request: RunRequest,
    instructions: &'static str,
    execution_lease: Option<Arc<tokio::sync::OwnedRwLockReadGuard<()>>>,
) -> Result<String, EngineError> {
    let (steer_tx, steer_rx) = tokio::sync::mpsc::channel::<SteerMessage>(1);
    let interrupt = CancellationToken::new();
    let _cancel_on_drop = interrupt.clone().drop_guard();
    let controls = RunControls {
        realtime: None,
        execution_lease,
        request_input: Box::new(|_questions: Vec<UserInputQuestion>| {
            let (tx, rx) = tokio::sync::oneshot::channel::<Vec<UserInputAnswer>>();
            let _ = tx.send(Vec::new());
            rx
        }),
        steering: steer_rx,
        interrupt: interrupt.clone(),
        turn: Default::default(),
    };
    let mut stream = harness
        .run_isolated(request, controls, instructions)
        .await?;
    let mut text = String::new();
    let mut completed = false;
    while let Some(event) = stream.next().await {
        match event? {
            AgentEvent::TextDelta { text: delta } => text.push_str(&delta),
            AgentEvent::ToolCall { .. } => {
                return Err(EngineError::Other(
                    "isolated run attempted to use a tool".into(),
                ));
            }
            AgentEvent::Error { message } => {
                return Err(EngineError::Other(format!("isolated run error: {message}")));
            }
            AgentEvent::Done { status, error, .. } => {
                if status == DoneStatus::Completed {
                    completed = true;
                    break;
                }
                return Err(EngineError::Other(format!(
                    "isolated run ended {status:?}: {}",
                    error.unwrap_or_default()
                )));
            }
            _ => {}
        }
    }
    drop(steer_tx); // keep the mailbox open for the run's whole lifetime
    if completed {
        Ok(text)
    } else {
        Err(EngineError::Other(
            "isolated run ended without completion".into(),
        ))
    }
}

/// Short, single-line prompts with no code blocks, URLs, or file paths are
/// already concise session titles: avoid spawning a throwaway LLM subprocess
/// just to summarize `"hi"` or `"check status"`.
fn direct_title_from_prompt(prompt: &str) -> Option<String> {
    let display = zuse_protocol::file_mentions::mention_display_text(prompt);
    let trimmed = display.trim();
    if trimmed.is_empty()
        || trimmed.contains('\n')
        || trimmed.contains("```")
        || trimmed.contains('/')
        || trimmed.contains("://")
    {
        return None;
    }
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    if words.is_empty() || words.len() > 4 {
        return None;
    }
    let candidate = clean_title(&words.join(" "));
    (candidate.chars().count() <= 32 && usable_automatic_title(&candidate)).then_some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stuck_k_titles_can_be_repaired_but_concurrent_user_renames_win() {
        assert!(needs_title(None));
        assert!(needs_title(Some("k")));
        assert!(needs_title(Some(" K ")));
        assert!(can_apply_title(Some("k"), Some("k")));
        assert!(!can_apply_title(None, Some("k")));
        assert!(!can_apply_title(Some("k"), Some("My session")));
        assert!(!needs_title(Some("Fix Login Flow")));
        assert!(
            !needs_title(Some("C")),
            "other manual one-character titles are preserved"
        );
        assert!(
            !usable_automatic_title(&first_words("k")),
            "fallback cannot reintroduce k"
        );
    }

    #[test]
    fn direct_title_skips_llm_for_short_plain_prompts_only() {
        assert_eq!(direct_title_from_prompt("hi").as_deref(), Some("hi"));
        assert_eq!(
            direct_title_from_prompt("  hey there  ").as_deref(),
            Some("hey there")
        );
        assert_eq!(
            direct_title_from_prompt("fix login bug").as_deref(),
            Some("fix login bug")
        );
        assert_eq!(direct_title_from_prompt("k"), None);
        assert_eq!(direct_title_from_prompt("fix src/auth.rs"), None);
        assert_eq!(
            direct_title_from_prompt(
                "Please refactor the authentication middleware to support refresh tokens"
            ),
            None
        );
        assert_eq!(direct_title_from_prompt("line one\nline two"), None);
        assert_eq!(direct_title_from_prompt("check ```code```"), None);
    }
}
