//! Which of its agent's own conversations a chat continues, for going back to
//! an earlier message: the agent has to forget what the chat no longer shows.
use super::*;
use zuse_providers::SessionCut;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentSession {
    id: String,
    cwd: String,
    harness: HarnessId,
}

impl SessionsEngine {
    /// The conversation the chat's next message would continue.
    pub(crate) fn agent_session(&self, chat_id: &str) -> Option<AgentSession> {
        let (id, cwd) = self.inner.known_session(chat_id)?;
        let harness = self.inner.harness_session_owner(chat_id, &id)?;
        Some(AgentSession { id, cwd, harness })
    }

    /// Continue `session` from the next message on. With `None` that message
    /// starts a new one, which gets the chat's messages to read.
    pub(crate) fn set_agent_session(&self, chat_id: &str, session: Option<&AgentSession>) {
        if let Some(session) = session {
            self.inner.remember_owned_harness_session(
                chat_id,
                &session.id,
                &session.cwd,
                session.harness,
            );
            return;
        }
        // An empty id stops every older source from being used instead.
        lock(&self.inner.harness_sessions).insert(
            chat_id.to_owned(),
            HarnessSessionRef {
                harness: None,
                session_id: String::new(),
                cwd: String::new(),
            },
        );
        if let Some(workspace) = self.inner.workspace() {
            workspace.set_chat_harness_session(chat_id, "", "");
        }
    }

    /// A copy of `session` that ends before the message `entries[at]`. `None`
    /// when its agent has no such copy to give.
    pub(crate) async fn agent_session_before(
        &self,
        session: &AgentSession,
        entries: &[SessionMessageEntry],
        at: usize,
    ) -> Option<AgentSession> {
        let sent: Vec<(usize, String)> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.role == MessageRole::User)
            .map(|(at, entry)| (at, delivered(entry, session.harness)))
            .collect();
        let prompt = &sent.iter().find(|(sent_at, _)| *sent_at == at)?.1;
        let alike = |later: bool| {
            sent.iter()
                .filter(|(sent_at, other)| {
                    (!later || *sent_at > at) && other.trim_end().ends_with(prompt.trim_end())
                })
                .count()
        };
        let cut = SessionCut {
            session_id: session.id.clone(),
            cwd: session.cwd.clone(),
            prompt: prompt.clone(),
            alike: alike(false),
            alike_after: alike(true),
        };
        let harness = self.inner.registry.resolve(session.harness).ok()?;
        match harness.fork_session_before(&cut).await {
            Ok(id) => Some(AgentSession {
                id: id?,
                ..session.clone()
            }),
            Err(error) => {
                tracing::warn!(%error, "the agent's conversation could not be copied");
                None
            }
        }
    }

    /// The failed turn was taken out of the chat.
    pub(crate) fn clear_failed_status(&self, chat_id: &str) {
        let failed = lock(&self.inner.statuses)
            .get(chat_id)
            .is_some_and(|session| session.status == SessionStatus::Errored);
        if failed {
            self.set_status(chat_id, SessionStatus::Idle, false);
        }
    }
}

impl AgentSession {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
}

/// A message's text as `harness` received it.
fn delivered(entry: &SessionMessageEntry, harness: HarnessId) -> String {
    let text: String = entry
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let text = zuse_protocol::invocation::harness_prompt(&text, harness);
    if harness == HarnessId::Codex {
        zuse_protocol::invocation::invocation_prompt(&text)
    } else {
        text
    }
}
