//! Claude Code's MCP servers over its control channel.
//!
//! `mcp_status`, `mcp_read_resource` and `mcp_call` run beside the turn, and a
//! call's result stays out of the model's context. The CLI applies its own
//! permission rules to a call and asks through `can_use_tool` like any other
//! tool. Verified live against CLI 2.1.358.
use super::wire::{ControlRequestFrame, ControlResponseBody, control_response_line};
use crate::mcp::{FoundTool, McpError, McpJob, McpReply};
use serde_json::{Value, json};
use std::collections::HashMap;

/// What the CLI must announce: it lists what a tool's view is, and it checks
/// permissions before running a call of ours. One that doesn't know
/// `check_permissions` would run the call without them.
const REQUIRED: [&str; 2] = ["mcp_tool_ui_meta_v1", "mcp_call_check_permissions_v1"];

/// How the CLI names the calls it asks about on our behalf.
const CALL_ID: &str = "toolu_mcp_call_";

pub(super) fn supported(capabilities: &[String]) -> bool {
    REQUIRED
        .iter()
        .all(|required| capabilities.iter().any(|has| has == required))
}

/// Requests sent to the CLI and not answered yet.
#[derive(Default)]
pub(super) struct McpCalls {
    sent: u64,
    waiting: HashMap<String, Waiting>,
}

enum Waiting {
    Find {
        called_as: String,
        reply: McpReply<FoundTool>,
    },
    Read(McpReply<Value>),
    Call {
        tool: String,
        arguments: Value,
        approved: bool,
        /// The CLI asked, and the person has not agreed yet.
        refused: bool,
        reply: McpReply<Value>,
    },
}

impl McpCalls {
    /// The line that sends `job` to the CLI.
    pub fn start(&mut self, job: McpJob) -> String {
        self.sent += 1;
        let id = format!("zuse_mcp_{}", self.sent);
        let (request, waiting) = match job {
            McpJob::Find {
                server,
                tool,
                reply,
            } => (
                json!({ "subtype": "mcp_status" }),
                Waiting::Find {
                    called_as: tool_name(&server, &tool),
                    reply,
                },
            ),
            McpJob::Read { server, uri, reply } => (
                json!({ "subtype": "mcp_read_resource", "serverName": server, "uri": uri }),
                Waiting::Read(reply),
            ),
            McpJob::Call {
                server,
                tool,
                arguments,
                approved,
                reply,
            } => {
                let tool = tool_name(&server, &tool);
                (
                    json!({
                        "subtype": "mcp_call",
                        "tool": tool,
                        "arguments": arguments,
                        "result_not_for_model": true,
                        "check_permissions": true,
                    }),
                    Waiting::Call {
                        tool,
                        arguments,
                        approved,
                        refused: false,
                        reply,
                    },
                )
            }
        };
        self.waiting.insert(id.clone(), waiting);
        json!({ "type": "control_request", "request_id": id, "request": request }).to_string()
    }

    /// Take the CLI's answer to one of these requests.
    pub fn answer(&mut self, body: &ControlResponseBody) {
        let Some(waiting) = self.waiting.remove(&body.request_id) else {
            return;
        };
        let result = match &body.error {
            Some(error) => Err(McpError::Failed(error.clone())),
            None => Ok(body.response.clone()),
        };
        match waiting {
            Waiting::Find { called_as, reply } => {
                let found = result.and_then(|status| {
                    find(&status, &called_as)
                        .ok_or_else(|| McpError::Failed("The tool is not available.".into()))
                });
                let _ = reply.send(found);
            }
            Waiting::Read(reply) => {
                let _ = reply.send(result);
            }
            Waiting::Call { refused, reply, .. } => {
                let _ = reply.send(if refused {
                    Err(McpError::NeedsApproval)
                } else {
                    result
                });
            }
        }
    }

    /// Answer a permission question the CLI asks about one of these calls.
    /// `None` when it is about something else.
    ///
    /// The host already asked the person about a tool that changes something.
    /// So a question that comes only from the permission mode is settled; one
    /// from a rule the person wrote is passed on.
    ///
    /// The CLI doesn't say which call it means. Of two that look the same, one
    /// may be approved and the other not, so then neither runs.
    pub fn permission(&mut self, frame: &ControlRequestFrame) -> Option<String> {
        let request = &frame.request;
        if request.subtype != "can_use_tool" || !request.tool_use_id.starts_with(CALL_ID) {
            return None;
        }
        let mut asked: Vec<(bool, &mut bool)> = self
            .waiting
            .values_mut()
            .filter_map(|waiting| match waiting {
                Waiting::Call {
                    tool,
                    arguments,
                    approved,
                    refused,
                    ..
                } if *tool == request.tool_name && *arguments == request.input => {
                    Some((*approved || request.checked_call_ask_only, refused))
                }
                _ => None,
            })
            .collect();
        let allowed =
            !asked.is_empty() && asked.iter().all(|(agreed, refused)| *agreed && !**refused);
        if !allowed {
            asked.iter_mut().for_each(|(_, refused)| **refused = true);
        }
        let response = if allowed {
            super::wire::allow_response(request.input.clone())
        } else {
            json!({ "behavior": "deny", "message": "The person has not approved this call." })
        };
        Some(control_response_line(&frame.request_id, response))
    }
}

/// The one listed tool the CLI calls `called_as`. Names lose characters on the
/// way there, so two tools can share one; then nobody can say which it was.
fn find(status: &Value, called_as: &str) -> Option<FoundTool> {
    let mut found = None;
    for server in status["mcpServers"].as_array()? {
        let Some(name) = server["name"].as_str() else {
            continue;
        };
        for definition in server["tools"].as_array().into_iter().flatten() {
            let Some(tool) = definition["name"].as_str() else {
                continue;
            };
            if tool_name(name, tool) != called_as {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(FoundTool {
                server: name.to_owned(),
                definition: definition.clone(),
            });
        }
    }
    found
}

/// How the CLI names an MCP tool.
fn tool_name(server: &str, tool: &str) -> String {
    let plain = |name: &str| -> String {
        name.chars()
            .map(|c| match c {
                'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '-' => c,
                _ => '_',
            })
            .collect()
    };
    let mut short = plain(server);
    // Connectors of the person's Claude account are tidied further.
    if server.starts_with("claude.ai ") {
        short = short
            .split('_')
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join("_");
    }
    format!("mcp__{short}__{}", plain(tool))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::wire::{Frame, parse_frame};
    use tokio::sync::oneshot;

    fn call(
        calls: &mut McpCalls,
        approved: bool,
    ) -> (Value, oneshot::Receiver<Result<Value, McpError>>) {
        let (reply, answer) = oneshot::channel();
        let line = calls.start(McpJob::Call {
            server: "my board".into(),
            tool: "add".into(),
            arguments: json!({ "name": "Ship" }),
            approved,
            reply,
        });
        (serde_json::from_str(&line).unwrap(), answer)
    }

    fn asks(ask_only: bool) -> ControlRequestFrame {
        let frame = json!({
            "type": "control_request", "request_id": "r1",
            "request": {
                "subtype": "can_use_tool", "tool_name": "mcp__my_board__add",
                "input": { "name": "Ship" }, "tool_use_id": "toolu_mcp_call_1",
                "checked_call_ask_only": ask_only,
            },
        });
        match parse_frame(&frame.to_string()).unwrap() {
            Frame::ControlRequest(request) => request,
            _ => unreachable!(),
        }
    }

    fn respond(calls: &mut McpCalls, response: Value) {
        let frame = json!({ "type": "control_response", "response": response });
        match parse_frame(&frame.to_string()).unwrap() {
            Frame::ControlResponse(response) => calls.answer(&response.response),
            _ => unreachable!(),
        }
    }

    fn behavior(line: Option<String>) -> String {
        let line: Value = serde_json::from_str(&line.unwrap()).unwrap();
        line["response"]["response"]["behavior"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn needs_a_cli_that_checks_permissions() {
        let has =
            |names: &[&str]| supported(&names.iter().map(|n| (*n).into()).collect::<Vec<_>>());
        assert!(has(&[
            "mcp_call_check_permissions_v1",
            "x",
            "mcp_tool_ui_meta_v1"
        ]));
        assert!(!has(&["mcp_tool_ui_meta_v1"]));
        assert!(!has(&[]));
    }

    #[test]
    fn a_question_from_the_mode_alone_is_already_answered() {
        let mut calls = McpCalls::default();
        let (line, mut answer) = call(&mut calls, false);
        assert_eq!(line["request"]["tool"], "mcp__my_board__add");
        assert_eq!(line["request"]["check_permissions"], true);
        assert_eq!(behavior(calls.permission(&asks(true))), "allow");
        respond(
            &mut calls,
            json!({ "subtype": "success", "request_id": line["request_id"], "response": { "content": [] } }),
        );
        assert_eq!(answer.try_recv().unwrap(), Ok(json!({ "content": [] })));
    }

    #[test]
    fn a_rule_the_person_wrote_asks_them_first() {
        let mut calls = McpCalls::default();
        let (line, mut answer) = call(&mut calls, false);
        assert_eq!(behavior(calls.permission(&asks(false))), "deny");
        respond(
            &mut calls,
            json!({ "subtype": "error", "request_id": line["request_id"], "error": "denied" }),
        );
        assert_eq!(answer.try_recv().unwrap(), Err(McpError::NeedsApproval));

        let (_, _answer) = call(&mut calls, true);
        assert_eq!(behavior(calls.permission(&asks(false))), "allow");
    }

    #[test]
    fn of_two_calls_that_look_the_same_both_need_a_yes() {
        let mut calls = McpCalls::default();
        let (first, mut approved) = call(&mut calls, true);
        let (second, mut other) = call(&mut calls, false);
        assert_eq!(behavior(calls.permission(&asks(false))), "deny");
        assert_eq!(behavior(calls.permission(&asks(false))), "deny");
        for line in [first, second] {
            respond(
                &mut calls,
                json!({ "subtype": "error", "request_id": line["request_id"], "error": "denied" }),
            );
        }
        assert_eq!(approved.try_recv().unwrap(), Err(McpError::NeedsApproval));
        assert_eq!(other.try_recv().unwrap(), Err(McpError::NeedsApproval));
    }

    #[test]
    fn a_question_about_no_call_of_ours_is_refused_or_left_alone() {
        let mut calls = McpCalls::default();
        assert_eq!(behavior(calls.permission(&asks(true))), "deny");
        let mut other = asks(true);
        other.request.tool_use_id = "toolu_01".into();
        assert_eq!(calls.permission(&other), None);
    }

    #[test]
    fn finds_a_tool_by_the_name_the_cli_gave_it() {
        let status = json!({ "mcpServers": [
            { "name": "my board", "tools": [{ "name": "add" }, { "name": "show.all" }, { "name": "show all" }] },
            { "name": "claude.ai Notes (new)", "tools": [{ "name": "add" }] },
            { "name": "offline" },
        ]});
        let found =
            |server, tool| find(&status, &tool_name(server, tool)).map(|found| found.server);
        assert_eq!(found("my_board", "add").as_deref(), Some("my board"));
        assert_eq!(
            found("claude_ai_Notes_new", "add").as_deref(),
            Some("claude.ai Notes (new)")
        );
        assert_eq!(found("my_board", "show_all"), None, "two tools share it");
        assert_eq!(found("my_board", "gone"), None);
    }
}
