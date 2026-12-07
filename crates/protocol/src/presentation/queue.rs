//! Queue controls use the host's delivery barrier and explicit RPC outcomes.
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueAction {
    Move,
    Remove,
    Steer,
    SendNow,
}
impl QueueAction {
    pub fn method(self) -> &'static str {
        match self {
            Self::Move => crate::methods::MOVE_QUEUED_MESSAGE,
            Self::Remove => crate::methods::REMOVE_QUEUED_MESSAGE,
            Self::Steer => crate::methods::STEER_QUEUED_MESSAGE_NOW,
            Self::SendNow => crate::methods::SEND_QUEUED_MESSAGE_NOW,
        }
    }
    pub fn confirmed(self, reply: &Value) -> Option<bool> {
        reply[match self {
            Self::Move => "changed",
            Self::Remove => "removed",
            Self::Steer | Self::SendNow => "sent",
        }]
        .as_bool()
    }
}

/// The single trailing action a queue row advertises and executes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueuePrimaryAction {
    Steer,
    SendNext,
    SendNow,
}

impl QueuePrimaryAction {
    pub fn action(self) -> QueueAction {
        match self {
            Self::Steer | Self::SendNext => QueueAction::Steer,
            Self::SendNow => QueueAction::SendNow,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Steer => "Steer",
            Self::SendNext => "Send next",
            Self::SendNow => "Send now",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Self::Steer => "Steer (keep current work running)",
            Self::SendNext => "Send at the next turn (this agent cannot steer mid-turn)",
            Self::SendNow => "Send now (interrupt)",
        }
    }
}

/// Text uses the live mailbox, including providers that consume at turn boundaries.
/// Attachments still require a new request and advertise the interruption.
pub fn queue_primary_action(
    delivery_blocked: bool,
    host_supports_actions: bool,
    has_attachments: bool,
    steers_mid_turn: bool,
) -> Option<QueuePrimaryAction> {
    (!delivery_blocked && host_supports_actions).then_some(if has_attachments {
        QueuePrimaryAction::SendNow
    } else if steers_mid_turn {
        QueuePrimaryAction::Steer
    } else {
        QueuePrimaryAction::SendNext
    })
}

/// Bind all queue/transcript/command operations to the chat's execution host.
/// A reconnect must use the same scope as the original subscription/action.
pub fn chat_request(chat: &Value, params: Value) -> Value {
    let mut params = params.as_object().cloned().unwrap_or_else(Map::new);
    params.insert("chatId".into(), chat["id"].clone());
    params.insert("targetDeviceId".into(), chat["deviceId"].clone());
    Value::Object(params)
}

pub struct QueueRowDetails {
    pub title: String,
    pub attachment_count: usize,
    pub blocked: Option<&'static str>,
    pub valid_id: bool,
}
impl QueueRowDetails {
    pub fn allows(&self, action: QueueAction) -> bool {
        self.valid_id
            && match action {
                QueueAction::Move | QueueAction::Remove => true,
                QueueAction::SendNow => self.blocked.is_none(),
                QueueAction::Steer => self.blocked.is_none() && self.attachment_count == 0,
            }
    }
}
pub fn queue_row_details(row: &Value) -> QueueRowDetails {
    let parsed = crate::message_attachments::parse(row["text"].as_str().unwrap_or_default());
    let mut files = std::collections::BTreeSet::new();
    for attachment in &parsed.attachments {
        files.insert(attachment.path.as_str());
    }
    let invalid_attachments = !row["attachments"].is_null()
        && (!row["attachments"].is_array()
            || row["attachments"]
                .as_array()
                .is_some_and(|files| files.iter().any(|file| !file.is_string())));
    for file in row["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        files.insert(file);
    }
    let attachment_count = files.len();
    let title = parsed.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let blocked = if invalid_attachments {
        Some("Attachment data unavailable")
    } else if row["deliveryGate"].is_null() {
        None
    } else {
        Some(match row["deliveryGate"]["kind"].as_str() {
            Some("editing") => "Being edited",
            Some("reviewRequired") => "Review required",
            _ => "Waiting for host review",
        })
    };
    QueueRowDetails {
        title: if title.is_empty() {
            if attachment_count > 0 {
                format!(
                    "({attachment_count} file{})",
                    if attachment_count == 1 { "" } else { "s" }
                )
            } else {
                "(empty)".into()
            }
        } else {
            title
        },
        attachment_count,
        blocked,
        valid_id: row["id"].as_str().is_some_and(|id| !id.is_empty()),
    }
}

/// The host's acquisition receipt is the only authority to replace a draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueEditLease {
    pub id: String,
    pub text: String,
    pub attachments: Vec<String>,
    pub base_text_hash: String,
}
pub fn queue_edit_lease(reply: &Value) -> Option<QueueEditLease> {
    if reply["outcome"] != "acquired" || reply["expiresAtMs"].as_i64()? <= 0 {
        return None;
    }
    let id = reply["leaseId"]
        .as_str()
        .filter(|value| !value.is_empty())?;
    let hash = reply["baseTextHash"]
        .as_str()
        .filter(|value| !value.is_empty())?;
    let attachments = reply["attachments"]
        .as_array()?
        .iter()
        .map(|path| {
            path.as_str()
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(QueueEditLease {
        id: id.into(),
        text: reply["text"].as_str()?.into(),
        attachments,
        base_text_hash: hash.into(),
    })
}
pub fn queue_edit_review_matches(row: &Value, lease: &str) -> bool {
    !lease.is_empty()
        && row["deliveryGate"]["kind"] == "reviewRequired"
        && row["deliveryGate"]["previousLeaseId"].as_str() == Some(lease)
}
