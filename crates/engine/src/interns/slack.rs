//! The Slack channel an Intern is linked to. The cloud service owns the Slack
//! installation and enforces how often an Intern may post without being asked;
//! this side says whether someone asked.
use super::*;
use futures::future::BoxFuture;
use zuse_protocol::discord::{InternDiscordAction, InternDiscordRequest};
use zuse_protocol::slack::{InternSlackAction, InternSlackRequest};

/// Event ids of scheduled check-ins start with this.
pub(crate) const CHECK_IN_EVENT: &str = "automation-checkin-";

/// Where an automation's event stands.
pub(crate) struct EventProgress {
    pub acknowledged: bool,
    /// The coordinator chat and message that carry it.
    pub turn: Option<(String, String)>,
}

/// Calls the cloud service for an Intern: with the account on a computer of
/// the user's, with the runtime credential on a cloud computer.
pub trait RemoteSlack: Send + Sync {
    fn call(
        &self,
        intern: &Intern,
        request: InternSlackRequest,
    ) -> BoxFuture<'static, Result<serde_json::Value>>;
}

/// Calls the cloud service for an Intern's Discord connection on a cloud computer.
pub trait RemoteDiscord: Send + Sync {
    fn call(
        &self,
        intern: &Intern,
        request: InternDiscordRequest,
    ) -> BoxFuture<'static, Result<serde_json::Value>>;
}

/// The coordinator turn a Slack or Discord post comes from.
pub(crate) struct PostTurn {
    pub message_id: String,
    pub unprompted: bool,
}

impl Interns {
    /// The latest one wins: a cloud computer replaces the account's client.
    pub fn set_slack(&self, slack: Arc<dyn RemoteSlack>) {
        *self
            .inner
            .slack
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(slack);
    }

    pub fn set_discord(&self, discord: Arc<dyn RemoteDiscord>) {
        *self
            .inner
            .discord
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(discord);
    }

    /// The turn `chat` is in, from its transcript, and whether a person asked
    /// for it. Engine wakes, other agents and GitHub activity are not people.
    pub(crate) fn post_turn(
        &self,
        chat: &str,
        entries: &[zuse_model::SessionMessageEntry],
    ) -> Option<PostTurn> {
        use zuse_model::{MessagePart, MessageRole};
        use zuse_protocol::slack::MessageSource;
        let entry = entries.iter().rfind(|e| e.role == MessageRole::User)?;
        let mut sources = entry.parts.iter().filter_map(|part| match part {
            MessagePart::MessageSource { source, .. } => Some(source),
            _ => None,
        });
        let by_agent = sources.any(|source| {
            matches!(
                source,
                MessageSource::Intern { typed: false, .. } | MessageSource::GitHub { .. }
            )
        });
        Some(PostTurn {
            unprompted: by_agent || self.engine_queued_turn(chat, &entry.id),
            message_id: entry.id.clone(),
        })
    }

    pub(crate) async fn slack_call(
        &self,
        intern: &Intern,
        action: InternSlackAction,
        turn: Option<PostTurn>,
    ) -> Result<serde_json::Value> {
        let slack = self
            .inner
            .slack
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(slack) = slack else {
            return Ok(serde_json::json!({"linked":false}));
        };
        let (message_id, unprompted) = match (&action, turn) {
            // One post for a turn nobody asked for, whatever it says.
            (InternSlackAction::Post { .. }, Some(turn)) if turn.unprompted => (
                supervision::event_id(&["slack-turn", &turn.message_id]),
                true,
            ),
            (
                InternSlackAction::Post {
                    channel,
                    text,
                    thread,
                },
                Some(turn),
            ) => (
                supervision::event_id(&[
                    "slack-post",
                    &turn.message_id,
                    channel.as_deref().unwrap_or_default(),
                    thread.as_deref().unwrap_or_default(),
                    text,
                ]),
                false,
            ),
            (InternSlackAction::Post { .. }, None) => {
                bail!("Slack posts need a running conversation")
            }
            _ => (String::new(), false),
        };
        let request = InternSlackRequest {
            intern_id: None,
            chat_key: None,
            request: action,
            message_id,
            unprompted,
            persona: None,
        };
        slack.call(intern, request).await
    }

    pub(crate) async fn discord_call(
        &self,
        intern: &Intern,
        action: InternDiscordAction,
        turn: Option<PostTurn>,
    ) -> Result<serde_json::Value> {
        let discord = self
            .inner
            .discord
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(discord) = discord else {
            return Ok(serde_json::json!({"linked":false}));
        };
        let (message_id, unprompted) = match (&action, turn) {
            (InternDiscordAction::Post { .. }, Some(turn)) if turn.unprompted => (
                supervision::event_id(&["discord-turn", &turn.message_id]),
                true,
            ),
            (
                InternDiscordAction::Post {
                    channel,
                    text,
                    thread,
                },
                Some(turn),
            ) => (
                supervision::event_id(&[
                    "discord-post",
                    &turn.message_id,
                    channel,
                    thread.as_deref().unwrap_or_default(),
                    text,
                ]),
                false,
            ),
            (InternDiscordAction::Post { .. }, None) => {
                bail!("Discord posts need a running conversation")
            }
            _ => (String::new(), false),
        };
        let request = InternDiscordRequest {
            intern_id: None,
            request: action,
            message_id,
            unprompted,
        };
        discord.call(intern, request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interns::tests::create;
    use serde_json::json;

    #[test]
    fn only_people_ask_for_a_post() {
        let dir = tempfile::tempdir().unwrap();
        let interns = Interns::open(dir.path(), "local").unwrap();
        create(&interns, "release");
        let chat = interns.get("release").unwrap().coordinator_chat_id;
        let unprompted = |source: serde_json::Value| {
            let mut parts = vec![json!({"id":"t0","kind":"text","text":"hi"})];
            if !source.is_null() {
                parts.push(json!({"id":"source","kind":"messageSource","source":source}));
            }
            let entries = serde_json::from_value::<Vec<_>>(json!([
                {"id":"m","role":"user","createdAt":1,"deviceId":"local","parts":parts},
                {"id":"r","role":"assistant","createdAt":2,"deviceId":"local","parts":[]}
            ]))
            .unwrap();
            interns.post_turn(&chat, &entries).unwrap().unprompted
        };
        let intern = |typed: bool| {
            serde_json::to_value(zuse_protocol::slack::MessageSource::Intern {
                text: "hi".into(),
                sender: zuse_protocol::presentation::intern_message::InternSender {
                    intern_id: "other".into(),
                    chat_id: "other".into(),
                    name: "Other".into(),
                    avatar: None,
                    activity: false,
                    person: None,
                },
                typed,
            })
            .unwrap()
        };
        let slack = zuse_protocol::slack::MessageSource::Slack {
            text: "hi".into(),
            author: None,
            channel: None,
        };
        assert!(!unprompted(serde_json::Value::Null));
        assert!(!unprompted(intern(true)));
        assert!(!unprompted(serde_json::to_value(slack).unwrap()));
        assert!(unprompted(intern(false)));
        // What the engine queued stays unasked, whatever it looks like.
        interns.record_turn_summary("m", "Check-in").unwrap();
        assert!(unprompted(intern(true)));
    }
}
