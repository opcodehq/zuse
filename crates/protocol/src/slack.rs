//! Public Slack settings and attribution. Installation credentials are server-owned.
pub use crate::chat_bridges::{
    BETWEEN_PEOPLE, InternRequest, MessageSource, Persona, Service, TurnResult, avatar_id_ok,
    result_text,
};
use serde::{Deserialize, Serialize};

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

/// What an Intern does in the Slack channel it is linked to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InternSlackAction {
    /// List linked channels and other channels the Slack bot can read.
    Channels,
    /// Recent channel messages, newest last. `since` (ms) leaves out
    /// conversations without a message after it. Omit `channel` to read
    /// linked channels; pass a channel id to read any channel the bot is in.
    Read {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<i64>,
    },
    /// One conversation, from its first message.
    Thread {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        thread: String,
    },
    Post {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        text: String,
        /// Reply in this conversation instead of starting one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        /// Absolute paths of files on the Intern's computer to attach. The
        /// engine uploads them and sends only `uploads`; paths never leave
        /// the computer.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
        /// Engine to cloud: the sealed tickets [`InternSlackAction::PrepareFiles`]
        /// returned, for files whose bytes reached Slack. Servers from before
        /// files ignore it and post the text alone.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        uploads: Vec<String>,
    },
    /// Engine to cloud, before a post with files: Slack upload URLs the
    /// computer sends the bytes to directly. The bytes never pass through
    /// Zuse's servers.
    PrepareFiles {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        files: Vec<SlackFile>,
    },
}
/// A file an Intern attaches to a Slack post: its name and size in bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlackFile {
    pub name: String,
    pub size: u64,
}
/// The largest file an Intern may attach to a Slack post.
pub const SLACK_FILE_BYTES: u64 = 25 * 1024 * 1024;
/// The most files one Slack post may carry.
pub const SLACK_FILES_PER_POST: usize = 10;
/// The file types an Intern may attach: images and common documents.
pub const SLACK_FILE_TYPES: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "pdf", "txt", "md", "csv", "json", "log", "docx", "xlsx",
    "pptx",
];
/// Why a file can't be attached to a Slack post, in words for the agent;
/// `None` when it can. Both the engine and the cloud service check it.
pub fn slack_file_refusal(file: &SlackFile) -> Option<String> {
    let name = file.name.trim();
    if name.is_empty()
        || name.len() > 255
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
    {
        return Some(format!("\"{name}\" is not a usable file name."));
    }
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    if !SLACK_FILE_TYPES.contains(&extension.as_str()) {
        return Some(format!(
            "{name}: only images and common documents can be posted ({}).",
            SLACK_FILE_TYPES.join(", ")
        ));
    }
    if file.size == 0 {
        return Some(format!("{name} is empty."));
    }
    if file.size > SLACK_FILE_BYTES {
        return Some(format!(
            "{name} is larger than {} MB.",
            SLACK_FILE_BYTES / 1024 / 1024
        ));
    }
    None
}
/// What a post says when its files could not be attached because the Slack
/// install predates the `files:write` permission.
pub const SLACK_FILES_NEED_REINSTALL: &str = "(The attached files could not be posted: a Slack admin needs to reinstall Zuse in Slack to allow files.)";
/// What a post says when its files could not be attached for another reason.
pub const SLACK_FILES_FAILED: &str = "(The attached files could not be posted.)";
/// Runtime or engine to cloud: one Slack action for a linked Intern.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternSlackRequest {
    /// The Intern, on the cloud computer the credential belongs to.
    /// Sent as `zapperId`, the only name servers from before Zappers were
    /// renamed Interns read.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "zapperId",
        alias = "internId"
    )]
    pub intern_id: Option<String>,
    /// An Intern on the caller's own computer: its coordinator chat's link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_key: Option<String>,
    pub request: InternSlackAction,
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
/// Posts an Intern may make without being asked while nobody in the channel
/// answers it. Any reply to one, or a mention, starts the count again.
pub const UNPROMPTED_POSTS: i64 = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternSlackChannel {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub linked: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternSlackMessages {
    /// Not linked to a channel: there is nothing to read or post to.
    pub linked: bool,
    #[serde(default)]
    pub channel: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<InternSlackChannel>,
    #[serde(default)]
    pub messages: Vec<InternSlackMessage>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternSlackMessage {
    /// Slack's message id; also the conversation id of a top-level message.
    pub ts: String,
    pub author: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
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
mod project_ready_tests {
    use super::*;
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

    #[test]
    fn only_images_and_documents_under_the_cap_can_be_posted() {
        let file = |name: &str, size| SlackFile {
            name: name.into(),
            size,
        };
        assert!(slack_file_refusal(&file("card.PNG", 1)).is_none());
        assert!(slack_file_refusal(&file("report.pdf", SLACK_FILE_BYTES)).is_none());
        for refused in [
            file("card.png", SLACK_FILE_BYTES + 1),
            file("card.png", 0),
            file("tool.exe", 1),
            file("no-extension", 1),
            file("../card.png", 1),
            file("", 1),
        ] {
            assert!(slack_file_refusal(&refused).is_some(), "{refused:?}");
        }
        // Old servers read a post without files exactly as before.
        let post: InternSlackAction =
            serde_json::from_value(json!({"action":"post","text":"hi"})).unwrap();
        assert_eq!(
            serde_json::to_value(post).unwrap(),
            json!({"action":"post","text":"hi"})
        );
    }
}
