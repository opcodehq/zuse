//! Shared wire types for external chat bridges (Slack, Discord) talking to cloud Interns.
use serde::{Deserialize, Serialize};

/// Where a user-role message came from when no person typed it into this chat
/// (Slack, an Intern turn) or which workspace member typed it. Set by the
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
    /// A coordinator turn the Intern engine assembled: its brief, state and
    /// the user's message or thread updates. `text` is the user's own words
    /// when the turn carries them, otherwise a one-line summary of the
    /// updates. Older readers drop this part and show the full prompt.
    /// Stored in transcripts and read by older clients and computers under
    /// its pre-rename tag `zapper`.
    #[serde(rename = "zapper", alias = "intern")]
    Intern {
        text: String,
        sender: crate::presentation::intern_message::InternSender,
        /// The owner typed this turn: the transcript shows it as their own
        /// message, without the "Sent from Intern" header.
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
    /// A turn the review loop started: the change sent to the reviewer, or
    /// the reviewer's findings sent to the writer.
    #[serde(rename_all = "camelCase")]
    Review {
        text: String,
        /// Sent to the reviewer, which makes that conversation the reviewer's.
        #[serde(default)]
        to_reviewer: bool,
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
        matches!(self, Self::Intern { typed: true, .. })
    }
    /// Text to show instead of the stored prompt. Slack prompts carry thread
    /// context and Intern turns their brief; a member's message is shown as
    /// typed, so it has none.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Slack { text, .. }
            | Self::Intern { text, .. }
            | Self::GitHub { text, .. }
            | Self::Review { text, .. } => Some(text),
            Self::Member { .. } => None,
        }
    }
    /// The header shown above the short text.
    pub const INTERN_LABEL: &str = "Sent from Intern";
    pub fn label(&self) -> String {
        match self {
            Self::Intern { .. } => Self::INTERN_LABEL.into(),
            Self::GitHub { .. } | Self::Review { .. } => self.sender_name(),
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
            Self::Intern { sender, .. } => sender.name.clone(),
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
            Self::Review { .. } => "Review loop".into(),
            Self::Member { name, .. } => name.clone(),
        }
    }
    /// The same attribution header Intern messages use, so every message sent
    /// on someone's behalf reads alike.
    pub fn sender(&self) -> crate::presentation::intern_message::InternSender {
        if let Self::Intern { sender, .. } = self {
            return sender.clone();
        }
        let person = match self {
            Self::Member {
                subject,
                email,
                image_url,
                ..
            } => Some(crate::presentation::intern_message::SenderPerson {
                subject: subject.clone(),
                email: email.clone(),
                image_url: image_url.clone(),
            }),
            _ => None,
        };
        crate::presentation::intern_message::InternSender {
            intern_id: match self {
                Self::Member { membership_id, .. } => format!("member:{membership_id}"),
                Self::GitHub { .. } => "github".into(),
                Self::Review { .. } => "review".into(),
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

/// Where a person wrote to an Intern from outside Zuse.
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

/// A Slack or Discord request sent to an Intern. The coordinator reads who
/// asked and the ids it needs to answer in place; people see the channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InternRequest<'a> {
    pub service: Service,
    pub author: &'a str,
    pub team: &'a str,
    pub channel: &'a str,
    /// Missing from requests sent before the name was included.
    pub channel_name: Option<&'a str>,
    pub thread: &'a str,
    pub text: &'a str,
    /// Replies people sent each other in the thread since the Intern last
    /// took a request there, one per line: context, not a request. Not part
    /// of the message people see.
    pub between_people: Option<&'a str>,
}
/// Heads [`InternRequest::between_people`] in a request's prompt.
pub const BETWEEN_PEOPLE: &str =
    "Earlier in this thread, between people (not addressed to you, context only):";
impl<'a> InternRequest<'a> {
    /// Prefix carried by every external-chat coordinator command id so already
    /// released runtimes keep a completion receipt for Slack and Discord alike.
    pub const RECEIPT_PREFIX: &'static str = "cloud-slack-";
    /// Message ids the Slack and Discord workers give their requests.
    pub fn is_message_id(id: &str) -> bool {
        id.starts_with(Self::RECEIPT_PREFIX)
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

/// Who a mirrored message is posted as. Chat apps show `name` and an avatar the
/// cloud renders from `avatar`, still marked as coming from the Zuse app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Persona {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<crate::interns::InternAvatar>,
    /// The Intern's own picture, as the [`picture_path_ok`] path the bridge's
    /// `/pictures/` route serves. Shown instead of `avatar` when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}
impl Persona {
    /// Caps display names at 80 characters; avatar ids are short slugs.
    pub fn is_valid(&self) -> bool {
        let name = self.name.trim();
        !name.is_empty()
            && name.chars().count() <= 80
            && !name.chars().any(char::is_control)
            && self
                .avatar
                .as_ref()
                .is_none_or(|a| avatar_id_ok(&a.mascot) && avatar_id_ok(&a.color))
            && self.picture.as_deref().is_none_or(picture_path_ok)
    }
}
/// `{workspace}/{intern}/{hash}.{png|jpg}`: where a chat bridge serves a
/// Intern's own picture. The hash names the picture's bytes, so a new picture
/// gets a new address and an old one stops resolving.
pub fn picture_path_ok(path: &str) -> bool {
    let id_ok = |id: &str| {
        !id.is_empty()
            && id.len() <= 160
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    let mut parts = path.split('/');
    let (Some(workspace), Some(intern), Some(file), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Some((hash, extension)) = file.split_once('.') else {
        return false;
    };
    id_ok(workspace)
        && id_ok(intern)
        && hash.len() == 16
        && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && matches!(extension, "png" | "jpg")
}
pub fn avatar_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Runtime-owned completion for a specific external-chat request, carried in encrypted projections.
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

#[cfg(test)]
mod intern_request_tests {
    use super::{InternRequest, Service};

    #[test]
    fn a_request_round_trips_with_and_without_a_channel_name() {
        for (service, channel_name) in [
            (Service::Slack, Some("web")),
            (Service::Slack, None),
            (Service::Discord, Some("web")),
            (Service::Discord, None),
        ] {
            for between_people in [None, Some("@Sam: @Ada is it up?\n@Ada: @Sam checking")] {
                let request = InternRequest {
                    service,
                    author: "Ada Park",
                    team: "T1",
                    channel: "C1",
                    channel_name,
                    thread: "1788900120.114209",
                    text: "is it up?\n\nasking for Sam",
                    between_people,
                };
                assert_eq!(InternRequest::parse(&request.prompt()), Some(request));
            }
        }
        assert_eq!(
            InternRequest::parse("Ada in Slack (team T1, channel C1, thread 1.2):\n\nhi")
                .map(|r| r.text),
            Some("hi")
        );
        assert!(InternRequest::parse("We met in Slack (team call):\n\nnotes").is_none());
        assert!(InternRequest::is_message_id("cloud-slack-discord-abc"));
        assert!(!InternRequest::is_message_id("ordinary-msg"));
    }
}

#[cfg(test)]
mod picture_tests {
    use super::{Persona, picture_path_ok};

    #[test]
    fn a_picture_path_names_one_picture_of_one_intern() {
        assert!(picture_path_ok(
            "workspace_ab12/zap-1_x/0123456789abcdef.png"
        ));
        assert!(picture_path_ok("w/z/0123456789abcdef.jpg"));
        for bad in [
            "w/z/0123456789abcdef.gif",
            "w/z/0123456789ABCDEF.png",
            "w/z/0123456789abcde.png",
            "w/z/../0123456789abcdef.png",
            "../z/0123456789abcdef.png",
            "w/z/0123456789abcdef.png/x",
            "w/0123456789abcdef.png",
            "w/z%2F/0123456789abcdef.png",
        ] {
            assert!(!picture_path_ok(bad), "{bad}");
        }
        // Personas saved before pictures still load, and stay valid.
        let old: Persona =
            serde_json::from_str(r#"{"name":"Scout","avatar":{"mascot":"hex","color":"pink"}}"#)
                .unwrap();
        assert_eq!(old.picture, None);
        assert!(old.is_valid());
        let forged = Persona {
            picture: Some("../../v1/cloud/secrets".into()),
            ..old
        };
        assert!(!forged.is_valid());
    }
}
