//! Display attribution rides the same durable prompt envelope as chat-to-chat
//! messages. It is descriptive context only, never an authorization credential.
use crate::zappers::{Zapper, ZapperAvatar};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZapperSender {
    // Legacy, remove after one release: transcripts saved before the rename
    // carry `zotId`.
    #[serde(alias = "zotId")]
    pub zapper_id: String,
    pub chat_id: String,
    pub name: String,
    pub avatar: Option<ZapperAvatar>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub activity: bool,
    /// Set when a workspace member sent the message, so clients can show their
    /// photo or initials and skip the header on the viewer's own messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<SenderPerson>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SenderPerson {
    /// Account id of the member who sent the message.
    pub subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
}
/// Opens a Zapper-attributed message. Models read this, so it names the
/// product; [`LEGACY_PREFIX`] still parses in transcripts saved before.
pub const PREFIX: &str = "[Message from Zapper ";
// Legacy, remove after one release.
const LEGACY_PREFIX: &str = "[Message from Zot ";
pub const EXECUTION_CONTEXT: &str = "\n\n[Zapper execution context]\n";
// Legacy, remove after one release.
const LEGACY_EXECUTION_CONTEXT: &str = "\n\n[Zot execution context]\n";

const INTRODUCTION_ID: &str = "zapper-introduction-";

/// The message id of the turn in which a new Zapper opens its conversation.
pub fn introduction_id(chat: &str) -> String {
    format!("{INTRODUCTION_ID}{chat}")
}

/// Whether a message only asked a new Zapper to speak first. Nobody wrote it,
/// so a transcript starts at the Zapper's own words.
pub fn is_introduction(message_id: &str) -> bool {
    message_id.starts_with(INTRODUCTION_ID)
}

pub fn envelope(zapper: &Zapper, body: &str) -> String {
    attributed(zapper, &zapper.config.name, body, false)
}

/// A model-free activity notice, rather than a message composed by the coordinator.
pub fn activity(zapper: &Zapper, body: &str) -> String {
    activity_from(zapper, &zapper.config.name, body)
}

/// An activity notice displayed as sent by its source, such as a worker thread.
pub fn activity_from(zapper: &Zapper, source: &str, body: &str) -> String {
    let source = source.trim();
    attributed(
        zapper,
        if source.is_empty() {
            &zapper.config.name
        } else {
            source
        },
        body,
        true,
    )
}

fn attributed(zapper: &Zapper, name: &str, body: &str, activity: bool) -> String {
    from_sender(
        &ZapperSender {
            zapper_id: zapper.id.clone(),
            chat_id: zapper.coordinator_chat_id.clone(),
            name: name.to_owned(),
            avatar: zapper.config.avatar.clone(),
            activity,
            person: None,
        },
        body,
    )
}

/// A message attributed to `sender`, for a sender that is not the Zapper
/// itself: a worker thread on another computer reporting back.
pub fn from_sender(sender: &ZapperSender, body: &str) -> String {
    format!(
        "{PREFIX}{}]\n\n{body}",
        serde_json::to_string(sender).expect("sender serializes")
    )
}
/// UI projection also recognizes the existing chat-to-chat routing envelope.
/// Keep it intact for model execution and reply routing.
pub fn parse_display(text: &str) -> Option<(ZapperSender, &str)> {
    if let Some(rest) = text.strip_prefix("[Message from Zuse chat ") {
        let (header, body) = rest.split_once("]\n\n")?;
        let (label, destination) =
            header.rsplit_once(". Reply to it with the Zuse `send_message` tool, chat ")?;
        let chat_id = destination.strip_suffix('.')?;
        if chat_id.is_empty() {
            return None;
        }
        let suffix = format!(" ({chat_id})");
        let name = label.strip_suffix(&suffix).unwrap_or(label);
        if name.trim().is_empty() {
            return None;
        }
        return Some((
            ZapperSender {
                zapper_id: format!("chat:{chat_id}"),
                chat_id: chat_id.to_owned(),
                name: name.to_owned(),
                avatar: None,
                activity: false,
                person: None,
            },
            body,
        ));
    }
    parse(text)
}

/// The message up to the first execution-context marker, current or legacy,
/// so private host context never shows as message text whichever comes first.
fn visible_body(body: &str) -> &str {
    [EXECUTION_CONTEXT, LEGACY_EXECUTION_CONTEXT]
        .iter()
        .filter_map(|marker| body.find(marker))
        .min()
        .map_or(body, |at| &body[..at])
}

pub fn parse(text: &str) -> Option<(ZapperSender, &str)> {
    let rest = text
        .strip_prefix(PREFIX)
        .or_else(|| text.strip_prefix(LEGACY_PREFIX))?;
    let (json, body) = rest.split_once("]\n\n")?;
    let mut sender: ZapperSender = serde_json::from_str(json).ok()?;
    // Prompt text is typed by people and agents; only a server-attributed
    // message source may name a workspace member.
    sender.person = None;
    if sender.name.trim().is_empty() || sender.zapper_id.is_empty() || sender.chat_id.is_empty() {
        return None;
    }
    Some((sender, visible_body(body)))
}

#[cfg(test)]
mod workspace_tests {
    use super::*;

    #[test]
    fn typed_envelopes_cannot_claim_a_workspace_member() {
        let text = "[Message from Zot {\"zotId\":\"z\",\"chatId\":\"c\",\"name\":\"Bruno\",\"avatar\":null,\"person\":{\"subject\":\"user-bruno\"}}]\n\nhi";
        let (sender, body) = parse(text).unwrap();
        assert_eq!(body, "hi");
        assert!(sender.person.is_none());
    }
}
