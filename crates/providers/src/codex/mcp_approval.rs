//! `mcpServer/elicitation/request`: Codex asks permission to run an MCP tool
//! through a form elicitation with no fields, tagged `codex_approval_kind =
//! mcp_tool_call`. Only that exact shape is an approval. Everything else that
//! shares the method (an MCP server's own forms, sign-in links, device
//! verification) asks for content Zuse cannot collect and is cancelled.

use serde_json::{Value, json};
use zuse_protocol::{McpServer, UserInputAnswer, UserInputQuestion, permission::ToolApproval};

pub(super) const METHOD: &str = "mcpServer/elicitation/request";

/// The hosted connectors' server; its tools belong to a named connector.
const CONNECTORS_SERVER: &str = "codex_apps";
/// Argument text shown on the approval card, in characters.
const MAX_ARGUMENTS_SHOWN: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Accept,
    Decline,
    Cancel,
}

/// `_meta.persist` is deliberately never sent: Codex reads it as a session or
/// permanent grant. Lasting grants are the host's saved permission rules.
pub(super) fn response(action: Action) -> Value {
    match action {
        // The approval form has no fields, so its complete content is empty.
        Action::Accept => json!({ "action": "accept", "content": {} }),
        Action::Decline => json!({ "action": "decline" }),
        Action::Cancel => json!({ "action": "cancel" }),
    }
}

pub(super) fn is_tool_approval(params: &Value) -> bool {
    let schema = &params["requestedSchema"];
    params["mode"] == "form"
        && params["_meta"]["codex_approval_kind"] == "mcp_tool_call"
        && text(params, "serverName").is_some()
        && schema["properties"]
            .as_object()
            .is_some_and(|fields| fields.is_empty())
        && schema
            .get("required")
            .is_none_or(|required| required.is_null() || *required == json!([]))
}

/// Codex marks approvals a person must see even where tools run unprompted.
pub(super) fn requires_user(params: &Value) -> bool {
    params["_meta"]
        .get("codex_requires_user_input")
        .is_some_and(|required| *required != false)
}

/// A desktop tool on Zuse's own server, which the user allowed in Settings.
/// Codex names the server; a server registered for another environment is not
/// the one this run injected.
pub(super) fn authorized_desktop_tool(params: &Value, mcp: Option<&McpServer>) -> bool {
    mcp.is_some_and(|mcp| {
        params["environmentId"].is_null()
            && params["serverName"] == mcp.name.as_str()
            && text(&params["_meta"], "tool_name")
                .is_some_and(|tool| mcp.authorizes_desktop_tool(tool))
    })
}

/// The request's mode for logs: free text in a request may hold secrets.
pub(super) fn mode(params: &Value) -> &'static str {
    match params["mode"].as_str() {
        Some("form") => "form",
        Some("openai/form" | "openaiForm") => "openai form",
        Some("url") => "url",
        Some("openai/userVerification") => "user verification",
        _ => "unknown",
    }
}

/// An unanswered card (dropped bridge, stopped run) is not a user's "No".
pub(super) fn action_for(question: &UserInputQuestion, answers: &[UserInputAnswer]) -> Action {
    let mut answered = answers.iter().filter(|a| a.question_id == question.id);
    match (
        answered.next().map(|a| a.labels.as_slice()),
        answered.next(),
    ) {
        (Some([label]), None) if label.eq_ignore_ascii_case("yes") => Action::Accept,
        (Some([label]), None) if label.eq_ignore_ascii_case("no") => Action::Decline,
        _ => Action::Cancel,
    }
}

pub(super) fn question(params: &Value) -> UserInputQuestion {
    let meta = &params["_meta"];
    let server = text(params, "serverName").unwrap_or_default();
    let tool = text(meta, "tool_name");
    let arguments = meta.get("tool_params").filter(|value| !value.is_null());

    // Named from Codex's own identifiers. `message` is free text that an MCP
    // server could phrase to disguise what it is asking for.
    let owner = (server == CONNECTORS_SERVER)
        .then(|| text(meta, "connector_name"))
        .flatten()
        .unwrap_or(server);
    let mut body = match tool {
        Some(tool) => format!("Codex wants to run `{tool}` from {owner}. Allow it?"),
        None => format!("Codex wants to run a tool from {owner}. Allow it?"),
    };
    if let Some(arguments) = arguments.filter(|value| **value != json!({})) {
        let arguments = arguments.to_string();
        body.push_str("\n\n");
        body.extend(arguments.chars().take(MAX_ARGUMENTS_SHOWN));
        if arguments.chars().nth(MAX_ARGUMENTS_SHOWN).is_some() {
            body.push('…');
        }
    }

    let mut approval = ToolApproval::new(
        format!("codex:mcp:{server}:{}", tool.unwrap_or("unknown")),
        json!({
            "environmentId": params["environmentId"],
            "connectorId": meta["connector_id"],
            "linkId": meta["link_id"],
            "arguments": arguments,
        }),
        "Yes",
        "No",
    );
    // A reusable rule needs the exact tool and arguments.
    approval.force_prompt = tool.is_none() || arguments.is_none() || requires_user(params);

    UserInputQuestion {
        approval_prompt: None,
        approval: Some(approval),
        id: super::new_message_id(),
        header: "Approve tool".into(),
        question: body,
        options: vec!["Yes".into(), "No".into()],
        prefill: None,
        multiline: false,
        multi_select: false,
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str().filter(|text| !text.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Value {
        json!({
            "threadId": "thread", "turnId": "turn", "serverName": "zuse",
            "mode": "form", "message": "Allow?",
            "requestedSchema": {"type": "object", "properties": {}},
            "_meta": {
                "codex_approval_kind": "mcp_tool_call", "persist": ["session", "always"],
                "tool_name": "desktop_click", "tool_params": {"x": 1}
            }
        })
    }

    #[test]
    fn saved_rules_bind_the_exact_tool_and_arguments() {
        let first = question(&request()).approval.unwrap();
        assert!(!first.force_prompt);
        let mut next_turn = request();
        next_turn["turnId"] = json!("later");
        next_turn["message"] = json!("Worded differently");
        assert_eq!(question(&next_turn).approval.unwrap(), first);

        for (path, value) in [
            ("/serverName", json!("other")),
            ("/_meta/tool_name", json!("desktop_status")),
            ("/_meta/tool_params", json!({"x": 2})),
        ] {
            let mut changed = request();
            *changed.pointer_mut(path).unwrap() = value;
            assert_ne!(question(&changed).approval.unwrap(), first, "{path}");
        }
        for key in ["tool_name", "tool_params"] {
            let mut vague = request();
            vague["_meta"].as_object_mut().unwrap().remove(key);
            assert!(question(&vague).approval.unwrap().force_prompt, "{key}");
        }
    }

    #[test]
    fn the_card_names_the_tool_and_bounds_its_arguments() {
        let mut long = request();
        long["_meta"]["tool_params"] = json!({"text": "é".repeat(5000)});
        let question = question(&long).question;
        assert!(question.contains("`desktop_click` from zuse"));
        assert!(question.ends_with('…'));
        assert!(question.chars().count() < MAX_ARGUMENTS_SHOWN + 200);
    }

    #[test]
    fn only_one_clear_answer_decides() {
        let question = question(&request());
        let answer = |id: &str, labels: &[&str]| UserInputAnswer {
            question_id: id.into(),
            labels: labels.iter().map(|label| (*label).into()).collect(),
        };
        let id = question.id.as_str();
        for (answers, expected) in [
            (vec![answer(id, &["Yes"])], Action::Accept),
            (vec![answer(id, &["No"])], Action::Decline),
            (vec![], Action::Cancel),
            (vec![answer(id, &[])], Action::Cancel),
            (vec![answer("other", &["Yes"])], Action::Cancel),
            (vec![answer(id, &["Yes", "No"])], Action::Cancel),
            (
                vec![answer(id, &["Yes"]), answer(id, &["No"])],
                Action::Cancel,
            ),
        ] {
            assert_eq!(action_for(&question, &answers), expected, "{answers:?}");
        }
    }
}
