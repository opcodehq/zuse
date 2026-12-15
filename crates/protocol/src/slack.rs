//! Public Slack settings and attribution. Installation credentials are server-owned.
use serde::{Deserialize, Serialize};

/// Where a user-role message came from when no person typed it into this chat
/// (Slack, a Zapper turn) or which workspace member typed it. Set by the
/// server, engine or cloud computer, never by the client sending it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "_tag", rename_all = "lowercase")]
pub enum MessageSource {
    Slack {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
    },
    /// A coordinator turn the Zapper engine assembled: its brief, state and
    /// the user's message or thread updates. `text` is the user's own words
    /// when the turn carries them, otherwise a one-line summary of the
    /// updates. Older readers drop this part and show the full prompt.
    Zapper {
        text: String,
        sender: crate::presentation::zapper_message::ZapperSender,
        /// The owner typed this turn: the transcript shows it as their own
        /// message, without the "Sent from Zapper" header.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        typed: bool,
    },
    /// Activity on a pull request this chat owns: a comment, a review, a
    /// check result or a state change, delivered from the GitHub webhook.
    #[serde(rename = "github")]
    GitHub {
        text: String,
        /// `owner/name`.
        repository: String,
        number: u64,
        /// Where the activity is on GitHub (the comment, review or check).
        url: String,
        event: crate::pull_request_links::PullRequestEventKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<String>,
    },
    /// A workspace member who sent the message in a shared cloud chat.
    #[serde(rename_all = "camelCase")]
    Member {
        /// Account id of the sender.
        subject: String,
        membership_id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        email: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image_url: Option<String>,
    },
}
impl MessageSource {
    /// A coordinator turn that only carries what the owner typed.
    pub fn is_typed(&self) -> bool {
        matches!(self, Self::Zapper { typed: true, .. })
    }
    /// Text to show instead of the stored prompt. Slack prompts carry thread
    /// context and Zapper turns their brief; a member's message is shown as
    /// typed, so it has none.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Slack { text, .. } | Self::Zapper { text, .. } | Self::GitHub { text, .. } => {
                Some(text)
            }
            Self::Member { .. } => None,
        }
    }
    /// The header shown above the short text.
    pub const ZAPPER_LABEL: &str = "Sent from Zapper";
    pub fn label(&self) -> String {
        match self {
            Self::Zapper { .. } => Self::ZAPPER_LABEL.into(),
            Self::GitHub { .. } => self.sender_name(),
            Self::Slack {
                author, channel, ..
            } => match (author, channel) {
                (Some(author), Some(channel)) => format!("{author} in #{channel} · Slack"),
                (Some(author), None) => format!("{author} · Slack"),
                (None, Some(channel)) => format!("From #{channel} · Slack"),
                _ => "From Slack".into(),
            },
            Self::Member { name, .. } => format!("From {name}"),
        }
    }
    /// Who sent it, for a "Sent by …" header: "Ada in #eng · Slack", or "Slack".
    pub fn sender_name(&self) -> String {
        match self {
            Self::Zapper { sender, .. } => sender.name.clone(),
            Self::GitHub {
                repository,
                number,
                author,
                ..
            } => match author {
                Some(author) => format!("{author} on {repository}#{number} · GitHub"),
                None => format!("{repository}#{number} · GitHub"),
            },
            Self::Slack {
                author, channel, ..
            } => match (author, channel) {
                (Some(author), Some(channel)) => format!("{author} in #{channel} · Slack"),
                (Some(author), None) => format!("{author} · Slack"),
                (None, Some(channel)) => format!("#{channel} · Slack"),
                _ => "Slack".into(),
            },
            Self::Member { name, .. } => name.clone(),
        }
    }
    /// The same attribution header Zapper messages use, so every message sent
    /// on someone's behalf reads alike.
    pub fn sender(&self) -> crate::presentation::zapper_message::ZapperSender {
        if let Self::Zapper { sender, .. } = self {
            return sender.clone();
        }
        let person = match self {
            Self::Member {
                subject,
                email,
                image_url,
                ..
            } => Some(crate::presentation::zapper_message::SenderPerson {
                subject: subject.clone(),
                email: email.clone(),
                image_url: image_url.clone(),
            }),
            _ => None,
        };
        crate::presentation::zapper_message::ZapperSender {
            zapper_id: match self {
                Self::Member { membership_id, .. } => format!("member:{membership_id}"),
                Self::GitHub { .. } => "github".into(),
                _ => "slack".into(),
            },
            chat_id: String::new(),
            name: self.sender_name(),
            avatar: None,
            activity: false,
            person,
        }
    }
    pub fn is_slack(&self) -> bool {
        matches!(self, Self::Slack { .. })
    }
    pub fn is_github(&self) -> bool {
        matches!(self, Self::GitHub { .. })
    }
}

/// Where a person wrote to a Zapper from outside Zuse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Slack,
    Discord,
}
impl Service {
    pub fn name(self) -> &'static str {
        match self {
            Self::Slack => "Slack",
            Self::Discord => "Discord",
        }
    }
    /// What the service calls the space its channels belong to.
    fn space(self) -> &'static str {
        match self {
            Self::Slack => "team",
            Self::Discord => "server",
        }
    }
}

/// A Slack or Discord request sent to a Zapper. The coordinator reads who
/// asked and the ids it needs to answer in place; people see the channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZapperRequest<'a> {
    pub service: Service,
    pub author: &'a str,
    pub team: &'a str,
    pub channel: &'a str,
    /// Missing from requests sent before the name was included.
    pub channel_name: Option<&'a str>,
    pub thread: &'a str,
    pub text: &'a str,
    /// Replies people sent each other in the thread since the Zapper last
    /// took a request there, one per line: context, not a request. Not part
    /// of the message people see.
    pub between_people: Option<&'a str>,
}
/// Heads [`ZapperRequest::between_people`] in a request's prompt.
pub const BETWEEN_PEOPLE: &str =
    "Earlier in this thread, between people (not addressed to you, context only):";
impl<'a> ZapperRequest<'a> {
    /// Message ids the Slack and Discord workers give their requests.
    pub fn is_message_id(id: &str) -> bool {
        id.starts_with("cloud-slack-")
    }
    pub fn prompt(&self) -> String {
        let name = self
            .channel_name
            .map(|name| format!(", #{name}"))
            .unwrap_or_default();
        let between = self
            .between_people
            .filter(|lines| !lines.trim().is_empty())
            .map(|lines| format!("\n\n{BETWEEN_PEOPLE}\n{lines}"))
            .unwrap_or_default();
        format!(
            "{} in {} ({} {}, channel {}{name}, thread {}):\n\n{}{between}",
            self.author,
            self.service.name(),
            self.service.space(),
            self.team,
            self.channel,
            self.thread,
            self.text
        )
    }
    pub fn parse(prompt: &'a str) -> Option<Self> {
        let (header, text) = prompt.split_once("\n\n")?;
        let header = header.strip_suffix("):")?;
        let (service, (author, rest)) =
            [Service::Slack, Service::Discord]
                .into_iter()
                .find_map(|service| {
                    let mark = format!(" in {} ({} ", service.name(), service.space());
                    Some((service, header.rsplit_once(mark.as_str())?))
                })?;
        let (team, rest) = rest.split_once(", channel ")?;
        let (channel, thread) = rest.rsplit_once(", thread ")?;
        let (channel, channel_name) = match channel.split_once(", #") {
            Some((id, name)) => (id, Some(name)),
            None => (channel, None),
        };
        let (text, between_people) = match text.split_once(&format!("\n\n{BETWEEN_PEOPLE}\n")) {
            Some((text, lines)) => (text, Some(lines)),
            None => (text, None),
        };
        Some(Self {
            service,
            author,
            team,
            channel,
            channel_name,
            thread,
            text,
            between_people,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    pub project_id: String,
    pub agent: String,
    pub model: String,
}
/// The repository, agent and model new Slack threads use, for every Slack
/// link this member has in the workspace.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    pub project_id: String,
    pub agent: String,
    /// Empty: the agent's default model.
    #[serde(default)]
    pub model: String,
}
/// A Slack sign-in finished in a browser that the Zuse account must confirm
/// before that Slack user can start tasks.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingConnection {
    pub pending_id: String,
    pub team_id: String,
    pub team_name: String,
    pub slack_user_id: String,
    #[serde(default)]
    pub slack_user_name: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub team_id: String,
    pub team_name: String,
    pub slack_user_id: String,
    pub project_id: String,
    pub agent: String,
    pub model: String,
    /// Slack granted fewer permissions than Zuse asks for now (or the
    /// install predates recording them): reconnect to grant the rest.
    #[serde(default)]
    pub needs_reconnect: bool,
    #[serde(default)]
    pub missing_scopes: Vec<String>,
}

/// Who a mirrored message is posted as. Slack shows `name` and an avatar the
/// cloud renders from `avatar`, still marked as coming from the Zuse app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Persona {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<crate::zappers::ZapperAvatar>,
}
impl Persona {
    /// Slack caps display names at 80 characters; avatar ids are short slugs.
    pub fn is_valid(&self) -> bool {
        let name = self.name.trim();
        !name.is_empty()
            && name.chars().count() <= 80
            && !name.chars().any(char::is_control)
            && self
                .avatar
                .as_ref()
                .is_none_or(|a| avatar_id_ok(&a.mascot) && avatar_id_ok(&a.color))
    }
}
pub fn avatar_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// A channel a chat can be linked to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub team_id: String,
    pub team_name: String,
    pub channel_id: String,
    pub name: String,
    #[serde(default)]
    pub private: bool,
}

/// The Slack thread a chat mirrors into.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatLink {
    pub team_id: String,
    pub team_name: String,
    pub channel_id: String,
    pub channel_name: String,
    pub thread_ts: String,
    /// Off keeps the link but stops posting replies and accepting thread replies.
    pub sync: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permalink: Option<String>,
}

/// Cloud request: start a thread for `chat_key` in a channel.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LinkRequest {
    pub chat_key: String,
    pub team_id: String,
    pub channel_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<Persona>,
}

/// Cloud request: post one finished reply into a linked thread. `message_id`
/// makes the post idempotent across retries.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PostRequest {
    pub chat_key: String,
    pub message_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<Persona>,
}

/// A reply someone wrote in a linked Slack thread, waiting for its chat's engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxMessage {
    pub sequence: i64,
    pub chat_key: String,
    pub event_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
}

/// What a Zapper does in the Slack channel it is linked to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ZapperSlackAction {
    /// Recent channel messages, newest last. `since` (ms) leaves out
    /// conversations without a message after it.
    Read {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<i64>,
    },
    /// One conversation, from its first message.
    Thread { thread: String },
    Post {
        text: String,
        /// Reply in this conversation instead of starting one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
    },
}
/// Runtime or engine to cloud: one Slack action for a linked Zapper.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZapperSlackRequest {
    /// The Zapper, on the cloud computer the credential belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zapper_id: Option<String>,
    /// A Zapper on the caller's own computer: its coordinator chat's link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_key: Option<String>,
    pub request: ZapperSlackAction,
    /// Makes a post idempotent. Posts nobody asked for use their turn's id,
    /// so such a turn posts at most once.
    #[serde(default)]
    pub message_id: String,
    /// No person asked for this post; see [`UNPROMPTED_POSTS`].
    #[serde(default)]
    pub unprompted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<Persona>,
}
/// Posts a Zapper may make without being asked while nobody in the channel
/// answers it. Any reply to one, or a mention, starts the count again.
pub const UNPROMPTED_POSTS: i64 = 3;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZapperSlackMessages {
    /// Not linked to a channel: there is nothing to read or post to.
    pub linked: bool,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub messages: Vec<ZapperSlackMessage>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZapperSlackMessage {
    /// Slack's message id; also the conversation id of a top-level message.
    pub ts: String,
    pub author: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_app: bool,
    #[serde(default, skip_serializing_if = "zero")]
    pub replies: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_reply: Option<String>,
}
fn zero(n: &u64) -> bool {
    *n == 0
}
/// A Slack message id as milliseconds.
pub fn ts_millis(ts: &str) -> Option<i64> {
    let (seconds, fraction) = ts.split_once('.').unwrap_or((ts, "0"));
    let millis: i64 = fraction.get(..3).unwrap_or("0").parse().ok()?;
    seconds
        .parse::<i64>()
        .ok()?
        .checked_mul(1000)?
        .checked_add(millis)
}

/// Slack's per-message text limit is 40k; keep mirrored replies readable.
pub fn mirror_text(text: &str) -> String {
    let limit = 12_000;
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned() + "\n\n… Open Zuse for the full reply."
}

/// Runtime-owned completion for a specific Slack request, carried in encrypted projections.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnResult {
    pub completed_at: i64,
    pub text: String,
    pub status: crate::DoneStatus,
}

/// Keep completion receipts bounded in bytes without splitting UTF-8 characters.
pub fn result_text(text: &str) -> String {
    if text.len() <= 3400 {
        return text.to_owned();
    }
    let mut end = 3400;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned() + "\n\n… Open Zuse for the full result."
}

/// Whether new Slack threads can start on `project`, a row of the server's
/// launch projects. The server folds every launch requirement into
/// `prepared` and `supportsSlack`; clients and the server's own Slack paths
/// use only this check (a project's `state` stays `connected` on managed
/// bases, so it is not part of it).
pub fn project_ready(project: &serde_json::Value) -> bool {
    project["prepared"] == true
        && project["supportsSlack"] == true
        && project["projectId"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
}

/// A malformed settings reply must never reset the user's selected workspace.
pub fn settings_scope_matches(data: &serde_json::Value, expected: &str) -> bool {
    data["workspaceId"].as_str() == Some(expected)
        && data["executionAvailable"].is_boolean()
        && data["workspaces"].as_array().is_some_and(|choices| {
            choices.iter().all(|choice| {
                choice["id"].as_str().is_some_and(|id| !id.is_empty())
                    && choice["name"]
                        .as_str()
                        .is_some_and(|name| !name.trim().is_empty())
            }) && choices.iter().any(|choice| choice["id"] == "personal")
                && choices.iter().any(|choice| choice["id"] == expected)
        })
}

#[cfg(test)]
mod zapper_request_tests {
    use super::{Service, ZapperRequest};

    #[test]
<<<<<<< HEAD
    fn a_slack_request_round_trips_with_and_without_a_channel_name() {
        for channel_name in [Some("web"), None] {
            for between_people in [None, Some("@Sam: @Ada is it up?\n@Ada: @Sam checking")] {
                let request = ZapperRequest {
                    author: "Ada Park",
                    team: "T1",
                    channel: "C1",
                    channel_name,
                    thread: "1788900120.114209",
                    text: "is it up?\n\nasking for Sam",
                    between_people,
                };
                assert_eq!(ZapperRequest::parse(&request.prompt()), Some(request));
            }
=======
    fn a_request_round_trips_with_and_without_a_channel_name() {
        for (service, channel_name) in [
            (Service::Slack, Some("web")),
            (Service::Slack, None),
            (Service::Discord, Some("web")),
            (Service::Discord, None),
        ] {
            let request = ZapperRequest {
                service,
                author: "Ada Park",
                team: "T1",
                channel: "C1",
                channel_name,
                thread: "1788900120.114209",
                text: "is it up?\n\nasking for Sam",
            };
            assert_eq!(ZapperRequest::parse(&request.prompt()), Some(request));
>>>>>>> 2ced0ee0e (Talk to cloud Zappers from Discord)
        }
        assert_eq!(
            ZapperRequest::parse("Ada in Slack (team T1, channel C1, thread 1.2):\n\nhi")
                .map(|r| r.text),
            Some("hi")
        );
        assert!(ZapperRequest::parse("We met in Slack (team call):\n\nnotes").is_none());
    }
}

#[cfg(test)]
mod project_ready_tests {
    use super::project_ready;
    use serde_json::json;

    #[test]
    fn managed_projects_are_ready_while_their_state_stays_connected() {
        // Production rows: every project stays `connected` on managed bases.
        assert!(project_ready(&json!({
            "projectId": "project_1", "state": "connected",
            "prepared": true, "supportsSlack": true
        })));
        assert!(!project_ready(&json!({
            "projectId": "project_1", "state": "ready",
            "prepared": true, "supportsSlack": false
        })));
        assert!(!project_ready(&json!({
            "projectId": "project_1", "prepared": false, "supportsSlack": true
        })));
        assert!(!project_ready(
            &json!({"prepared": true, "supportsSlack": true})
        ));
    }
}
