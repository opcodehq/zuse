//! Automatic session titles from the first user prompt, written by
//! [`crate::text_generation`].
//! Only a parsed JSON naming reply counts: a failing provider answers in plain
//! text ("Limit reached"), which must never become a name. The prompt's first
//! words are the fallback, and only on the completed-turn retry. A user
//! rename always wins.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use zuse_protocol::pull_request_settings::BranchNaming;
use zuse_protocol::{HarnessId, RunRequest};

use crate::EngineError;
use crate::repos::Repos;
use crate::text_generation::{
    Conversation, Patience, Task, TextGenerator, Writer, clip, json_reply,
};
use crate::workspace_host::WorkspaceHost;

/// How much of a request its name is made from.
const REQUEST_MAX: usize = 8_000;

struct Inner {
    workspace: WorkspaceHost,
    texts: TextGenerator,
    repos: Repos,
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
    pub fn new(workspace: WorkspaceHost, texts: TextGenerator, repos: Repos) -> Self {
        Self {
            inner: Arc::new(Inner {
                workspace,
                texts,
                repos,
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

        // Re-read after the model call: a user may have named the chat or checked
        // out another branch while the throwaway generation was live.
        let original_title = chat.title.clone();
        let latest = self.inner.workspace.chat(chat_id)?.unwrap_or(chat);
        if !can_apply_title(original_title.as_deref(), latest.title.as_deref()) {
            return Ok(());
        }

        // Rename the worktree branch when the chat still sits on its original
        // branch (guards live inside rename_worktree_branch).
        if let (Some(chat_cwd), Some(branch)) = (&latest.cwd, &latest.branch)
            && original_title
                .as_deref()
                .is_none_or(|title| title.trim().is_empty())
            && self.inner.repos.git_defaults().branch_naming == BranchNaming::ChatTitle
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

    /// Ask the model for a name.
    async fn run_title_model(
        &self,
        turn_harness: HarnessId,
        turn: &RunRequest,
    ) -> Option<NamingReply> {
        let request =
            zuse_protocol::presentation::intern_threads::without_delegation_header(&turn.prompt);
        let input = format!(
            "Session request (JSON string):\n{}",
            serde_json::to_string(&clip(request, REQUEST_MAX)).ok()?
        );
        let raw = self
            .inner
            .texts
            .write(Task {
                conversation: &Conversation {
                    harness: turn_harness,
                    model: turn.model.clone(),
                    model_options: turn.model_options.clone(),
                },
                writer: Writer::Chosen,
                patience: Patience::Background,
                instructions: zuse_providers::TITLE_INSTRUCTIONS,
                input: &input,
            })
            .await
            .inspect_err(|error| tracing::debug!(%error, "no automatic chat title"))
            .ok()?;
        // The model answered cleanly without JSON (e.g. quota text or a fixed
        // reply): retrying immediately just burns tokens.
        let reply = parse_naming_reply(&raw);
        if reply.is_none() {
            tracing::debug!("automatic chat title reply was not a naming object");
        }
        reply
    }
}

/// The name in a reply. Anything else (plain text, an empty title) is
/// unusable.
fn parse_naming_reply(raw: &str) -> Option<NamingReply> {
    #[derive(serde::Deserialize)]
    struct Reply {
        #[serde(default)]
        title: Option<serde_json::Value>,
        #[serde(default)]
        branch: Option<serde_json::Value>,
    }
    let reply: Reply = json_reply(raw)?;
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
