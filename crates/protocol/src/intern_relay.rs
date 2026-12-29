//! A call on a cloud Intern, relayed through the server's command mailbox.
//!
//! Every client changes or reads a cloud Intern the same way: it asks the
//! server, which checks who may do it and seals the call into the computer's
//! mailbox. The computer runs it and seals the reply into its acknowledgment.
//! Nothing opens a connection to the computer itself, so team computers (which
//! accept none) work like personal ones.
use crate::control;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Mailbox kind of a relayed Intern call. Stored in the server's mailbox and
/// matched by every runtime, so it keeps its name from before Zappers were
/// renamed Interns.
pub const KIND: &str = "zuse.zapper.call";
/// Advertised by runtimes that run relayed Intern calls. Keeps its pre-rename
/// name so servers and runtimes of every version still find each other.
pub const CAPABILITY: &str = "rust-zapper-relay-v1";
/// Reads the next page of a reply too large for one acknowledgment:
/// `{internId, cursor}`, with the cursor the previous page named.
pub const PAGE_METHOD: &str = "InternReplyPage";
/// The methods a relayed call may use.
pub const METHODS: &[&str] = &[
    control::INTERN_COMMAND,
    control::INTERN_FILES,
    control::INTERN_EVENTS,
    control::INTERN_ISSUE,
    control::INTERN_DIGEST,
    control::INTERN_AUTOMATIONS,
    PAGE_METHOD,
    // Names from before Zappers were renamed Interns: clients send these
    // (see [`LEGACY_METHODS`]), so they are allowed too.
    "ZapperCommand",
    "ZapperFiles",
    "ZapperEvents",
    "ZapperIssue",
    "ZapperAutomations",
    "ZapperReplyPage",
];
/// Relayed method names from before Zappers were renamed Interns, with their
/// current names. A server or computer from before the rename only knows the
/// old names, so clients send these ([`wire_call`]) and every reader maps them
/// back ([`current_method`]). Legacy, remove after one release.
pub const LEGACY_METHODS: &[(&str, &str)] = &[
    ("ZapperCommand", control::INTERN_COMMAND),
    ("ZapperFiles", control::INTERN_FILES),
    ("ZapperEvents", control::INTERN_EVENTS),
    ("ZapperIssue", control::INTERN_ISSUE),
    ("ZapperAutomations", control::INTERN_AUTOMATIONS),
    ("ZapperReplyPage", PAGE_METHOD),
];
/// The current name of a relayed method sent by either name.
pub fn current_method(method: &str) -> &str {
    LEGACY_METHODS
        .iter()
        .find(|(old, _)| *old == method)
        .map_or(method, |(_, new)| new)
}
/// A relayed call as servers and computers of every version read it: the
/// pre-rename method name and request fields (`zapperId`).
pub fn wire_call(method: &str, params: Value) -> (String, Value) {
    let method = LEGACY_METHODS
        .iter()
        .find(|(_, new)| *new == method)
        .map_or(method, |(old, _)| old);
    (
        method.to_owned(),
        crate::interns::legacy::to_legacy_params(params),
    )
}
/// A relayed call from a sender of any version, with current names.
pub fn current_call(method: &str, params: Value) -> (String, Value) {
    (
        current_method(method).to_owned(),
        crate::interns::legacy::from_legacy_params(params),
    )
}
/// Largest sealed reply, kept under the mailbox's sealed-payload limit. A
/// bigger result is sent in [`Page`]s.
pub const REPLY_BYTES: usize = 120 * 1024;
/// Bytes of a result one page carries (base64 in the reply, under
/// [`REPLY_BYTES`]).
pub const PAGE_BYTES: usize = 84 * 1024;
/// Largest call parameters the server seals.
pub const PARAMS_BYTES: usize = 96 * 1024;

/// What the server seals for the computer. The Intern is the one living on
/// the computer the call is addressed to.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Call {
    pub command_id: String,
    pub session_id: String,
    pub method: String,
    pub params: Value,
}

/// What a client sends the server.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub command_id: String,
    pub method: String,
    pub params: Value,
}

/// The computer's sealed answer: the method's reply, or its error message.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    pub command_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Part of a result too large for one reply, in place of `result`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

/// One part of a large result: its JSON text's bytes from `offset`. `next`
/// names the following part ([`PAGE_METHOD`]); the last part has none.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub offset: usize,
    pub total: usize,
    /// base64url without padding.
    pub data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// Whether a call changes the Intern itself (its settings, status,
/// conversation or automations, or deletes it) rather than talking to it.
/// On a team Intern only its owner may. Anything unreadable counts as a change.
pub fn manages(method: &str, params: &Value) -> bool {
    use crate::automation::InternAutomationAction as Automation;
    use crate::interns::InternAction as Action;
    let (method, params) = current_call(method, params.clone());
    let params = &params;
    match method.as_str() {
        control::INTERN_COMMAND => {
            crate::interns::parse_command(params.clone()).map_or(true, |command| {
                matches!(
                    command.action,
                    Action::Create { .. }
                        | Action::Configure { .. }
                        | Action::SetIdentity { .. }
                        | Action::SetStatus { .. }
                        | Action::Delete
                        | Action::FreshConversation
                        | Action::AdoptWorker { .. }
                )
            })
        }
        control::INTERN_AUTOMATIONS => serde_json::from_value::<Automation>(params.clone())
            .map_or(true, |action| {
                !matches!(action, Automation::List | Automation::Runs { .. })
            }),
        control::INTERN_FILES
        | control::INTERN_EVENTS
        | control::INTERN_ISSUE
        | control::INTERN_DIGEST
        | PAGE_METHOD => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_status_and_deletion_are_changes_and_talking_is_not() {
        let command = |action: Value| json!({"commandId":"c","internId":"z","action":action});
        for action in [
            json!({"type":"setStatus","status":"paused"}),
            json!({"type":"delete"}),
            json!({"type":"freshConversation"}),
            json!({"type":"setIdentity","name":"Iris"}),
        ] {
            assert!(
                manages(control::INTERN_COMMAND, &command(action.clone())),
                "{action}"
            );
        }
        assert!(manages(control::INTERN_COMMAND, &json!({"nonsense":true})));
        assert!(!manages(control::INTERN_FILES, &json!({"internId":"z"})));
        assert!(!manages(
            control::INTERN_AUTOMATIONS,
            &json!({"internId":"z","action":"list"})
        ));
        assert!(manages(
            control::INTERN_AUTOMATIONS,
            &json!({"internId":"z","action":"delete","id":"a"})
        ));
        assert!(!manages(PAGE_METHOD, &json!({"internId":"z","cursor":"c"})));
        assert!(manages("Mutate", &json!({})));
        // Pre-rename names, as every client sends them, mean the same.
        assert!(manages(
            "ZapperCommand",
            &json!({"commandId":"c","zapperId":"z","action":{"type":"delete"}})
        ));
        assert!(!manages("ZapperFiles", &json!({"zapperId":"z"})));
        assert!(!manages(
            "ZapperReplyPage",
            &json!({"zapperId":"z","cursor":"c"})
        ));
    }

    /// A server or computer from before the rename only knows `zuse.zapper.call`,
    /// `rust-zapper-relay-v1`, the Zapper method names and `zapperId`.
    #[test]
    fn calls_go_out_under_pre_rename_names_and_read_back_under_either() {
        assert_eq!(KIND, "zuse.zapper.call");
        assert_eq!(CAPABILITY, "rust-zapper-relay-v1");
        let (method, params) = wire_call(
            control::INTERN_COMMAND,
            json!({"commandId":"c","internId":"z","action":{"type":"list"}}),
        );
        assert_eq!(method, "ZapperCommand");
        assert_eq!(params["zapperId"], "z");
        assert!(params.get("internId").is_none());
        assert_eq!(wire_call(PAGE_METHOD, json!({})).0, "ZapperReplyPage");
        assert_eq!(wire_call("Other", json!({})).0, "Other");
        for (old, new) in LEGACY_METHODS {
            assert!(METHODS.contains(old) && METHODS.contains(new), "{old}");
            let (method, params) = current_call(old, json!({"zapperId":"z"}));
            assert_eq!((method.as_str(), &params["internId"]), (*new, &json!("z")));
        }
    }
}
