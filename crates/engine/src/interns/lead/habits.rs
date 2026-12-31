//! How the owner answers their agents, from their own chats on this computer.
//! The lead reads it once, when it is started.
use super::*;
use crate::{DocHost, WorkspaceHost};
use zuse_model::MessageRole;
use zuse_protocol::presentation::intern_message;

const CHATS: usize = 60;
const REPLIES: usize = 200;
const REPLY_CHARS: usize = 300;
const AGENT_CHARS: usize = 200;

impl Interns {
    /// The owner's newest answers, newest first, without anything that looks
    /// like a secret. A chat's first message is a task, not an answer.
    pub(crate) fn owner_replies(
        &self,
        docs: &DocHost,
        workspace: &WorkspaceHost,
    ) -> Result<Vec<serde_json::Value>> {
        let owned: std::collections::HashSet<String> = self
            .attention_bindings()?
            .into_iter()
            .map(|binding| binding.chat_id)
            .collect();
        let mut chats = workspace.read_chats()?;
        chats.retain(|chat| {
            chat.device_id == self.inner.device && chat.is_top_level() && !owned.contains(&chat.id)
        });
        chats.sort_by_key(|chat| std::cmp::Reverse(chat.last_message_at));
        let mut replies = vec![];
        for chat in chats.iter().take(CHATS) {
            let Ok(doc) = docs.open(&chat.id) else {
                continue;
            };
            let mut before: Option<String> = None;
            for entry in doc.doc_arc().read_entries()? {
                if entry.role == MessageRole::Assistant {
                    before = supervision::turn_text(std::slice::from_ref(&entry), None).or(before);
                    continue;
                }
                let Some(text) = person::typed(&entry.parts)
                    .filter(|text| intern_message::written_by_person(&entry.id, text))
                else {
                    continue;
                };
                if let Some(agent) = before.take().filter(|_| !text.trim().is_empty()) {
                    replies.push((entry.created_at, agent, text));
                }
            }
        }
        replies.sort_by_key(|(at, _, _)| std::cmp::Reverse(*at));
        replies.truncate(REPLIES);
        // Masked before it is cut, so half a key can't slip through.
        let safe = |text: &str| zuse_providers::redact::redact_output(text);
        Ok(replies
            .into_iter()
            .map(|(_, agent, text)| {
                let agent = safe(&agent);
                let cut = agent.chars().count().saturating_sub(AGENT_CHARS);
                serde_json::json!({
                    "agentEnded": agent.chars().skip(cut).collect::<String>(),
                    "ownerWrote": one_line(&safe(&text), REPLY_CHARS),
                })
            })
            .collect())
    }
}
