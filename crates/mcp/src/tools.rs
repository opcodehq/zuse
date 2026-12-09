//! The tool catalog and its dispatch.
//!
//! Every tool is a thin composition of engine reads/writes from
//! [`Zuse`]; the only logic that lives here is argument resolution (chat
//! by prefix, project by path), sender attribution, and the "how do I
//! deliver a message to a chat in this state" choice the composer makes
//! for humans.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zuse_doc::SessionCommandPayload;
use zuse_protocol::{
    Chat, ChatConfig, HarnessId, ReasoningLevel, RunRequest, SandboxLevel, Session, SessionStatus,
    Space, UserInputAnswer,
};

use crate::transcript::{RenderOptions, RenderedMessage, render_entries};
use crate::zuse::{HarnessInfo, TurnOutcome, Zuse, session_for, short};

/// Default and ceiling for the blocking waits.
const MAX_BATCH: usize = 32;
const DEFAULT_WAIT: Duration = Duration::from_secs(600);
const MAX_WAIT: Duration = Duration::from_secs(3600);
/// A session row older than this is not trusted to still be working
/// (the UI's staleness window): a crashed host must not read as busy forever.
const SESSION_STALE: chrono::Duration = chrono::Duration::seconds(45);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
}

pub struct Tools {
    zuse: Arc<Zuse>,
    /// See [`crate::McpConfig::cloud_computers`].
    cloud_computers: bool,
    /// See [`crate::McpConfig::machine_setup`].
    machine_setup: bool,
    // Remember successful sends on this MCP connection so wait_for_turn after
    // wait:false also waits for a newly created chat with no session row yet.
    pending_turns: tokio::sync::Mutex<HashMap<String, Arc<PendingTurn>>>,
}

/// Zapper tools are named `zapper_*`; the pre-rename names in
/// `zappers::legacy::TOOLS` still route to the same operations for sessions
/// that listed tools before the rename (legacy, remove after one release).
fn zapper_tool(name: &str) -> bool {
    name.starts_with("zapper_") || zuse_protocol::zappers::legacy::current_tool(name).is_some()
}

/// The current name of a tool listed under its pre-rename name.
fn renamed(name: &str) -> &str {
    zuse_protocol::zappers::legacy::current_tool(name).unwrap_or(name)
}

/// The zapper_command description. Its action list is generated from the
/// command schema, so it names exactly the actions and fields the engine
/// accepts; the prose only adds what the schema can't say.
fn zapper_command_description() -> &'static str {
    static DESCRIPTION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DESCRIPTION.get_or_init(|| {
        format!(
            "Apply one Zapper command: commandId (new and unique; reuse only to retry a lost result), zapperId, expectedRevision (optional: the revision you read; it only conflicts when what the action depends on changed since, such as the issue you edit) and action {{type, ...fields}} (an object, or the same object as a JSON string). \
Actions (? = optional): {}. \
Shapes: details = {{title, description, doneCriteria, outOfScope, status, priority, owner {{type: zapper | thread (chatId)}}, assigned, parent, dueDate, labels, relations}}; editIssue replaces every field. askUser hands the issue to the user. closeIssue outcome is merged | dropped. delegate worker = {{chatId: zapper-worker-<commandId>, deviceId, spaceId, objective, followups: 0}}, model = {{harness, model}}, base = a ref such as origin/main. The optional worker.queuePosition is computed by the engine (1 = next); omit it from commands. decide decision = {{id, workerChatId, question, answer: null}}. writeFile expectedVersion is the file's current version; INSTRUCTIONS.md is the Zapper's purpose and working rules, and writing it also sets the purpose the app shows, from its first paragraph. \
Returns a compact result: the new revision, the changed issue, worker, decision or file, and a one-line summary. Pass fullState: true to get the whole Zapper state instead.",
            zuse_protocol::zappers::action_catalog()
        )
    })
}

/// The command schema plus the tool-only `fullState` flag.
fn zapper_command_schema() -> Value {
    let mut schema = zuse_protocol::zappers::command_schema();
    if let Some(properties) = schema["properties"].as_object_mut() {
        properties.insert(
            "fullState".into(),
            json!({"type": "boolean", "description": "Return the whole Zapper state instead of the compact result."}),
        );
    }
    schema
}

/// Compact a command's full-state reply. Anything unexpected passes through.
fn compact_command_result(args: &Value, result: Value) -> Value {
    let Ok(command) = zuse_protocol::zappers::parse_command(args.clone()) else {
        return result;
    };
    match serde_json::from_value::<Option<zuse_protocol::zappers::Zapper>>(result.clone()) {
        Ok(zapper) => zuse_protocol::zappers::command_summary(&command, zapper.as_ref()),
        Err(_) => result,
    }
}

/// zapper_events reads only what still needs acknowledging unless the
/// caller asks for `history`. Returns the engine request and that flag.
fn events_request(mut args: Value) -> (Value, bool) {
    let history = args
        .as_object_mut()
        .and_then(|o| o.remove("history"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    args["pending"] = json!(!history);
    (args, history)
}

/// zapper_issue without an issue reads the compact list of open issues;
/// `closed: true` adds closed ones and `full: true` asks for the whole board
/// as before. Returns the engine request and, for a list, whether closed
/// issues belong in it.
fn issue_request(mut args: Value) -> (Value, Option<bool>) {
    let Some(object) = args.as_object_mut() else {
        return (args, None);
    };
    let full = object.remove("full").and_then(|v| v.as_bool()) == Some(true);
    let closed = object.get("closed").and_then(|v| v.as_bool()) == Some(true);
    if full || object.get("issueId").is_some_and(|v| !v.is_null()) {
        object.remove("closed");
        return (args, None);
    }
    object.insert("list".into(), json!(true));
    (args, Some(closed))
}

/// An engine from before the compact list answers with the whole board;
/// list it here so the caller reads the same shape either way.
fn issue_reply(reply: Value, list: Option<bool>) -> Value {
    match list {
        Some(closed) if reply.get("config").is_some() => {
            zuse_protocol::zappers::board_list(&reply, closed)
        }
        _ => reply,
    }
}

fn coordinator_tool(name: &str) -> bool {
    zapper_tool(name)
        || matches!(
            name,
            "whoami"
                | "list_devices"
                | "list_projects"
                | "list_harnesses"
                | "list_models"
                | "list_chats"
                | "get_chat"
                | "read_chat"
                | "wait_for_turn"
        )
}

fn chat_key_schema(extra: Value) -> Value {
    let mut properties = json!({
        "chat": {
            "type": "string",
            "description": "Chat id, unique id prefix, or exact title."
        }
    });
    if let (Some(base), Some(more)) = (properties.as_object_mut(), extra.as_object()) {
        for (k, v) in more {
            base.insert(k.clone(), v.clone());
        }
    }
    json!({ "type": "object", "properties": properties, "required": ["chat"] })
}

fn device_schema() -> Value {
    json!({ "type": "string", "description": "Host device id or exact name. Omit for the local engine." })
}

/// The device ID of the user's computer called `wanted` (any case), from
/// the cloud's `computers` list.
fn computer_named(computers: &Value, wanted: &str) -> anyhow::Result<String> {
    let all = computers.as_array().map(Vec::as_slice).unwrap_or_default();
    let wanted = wanted.trim();
    let matches: Vec<&Value> = all
        .iter()
        .filter(|c| {
            c["name"]
                .as_str()
                .is_some_and(|name| name.trim().eq_ignore_ascii_case(wanted))
        })
        .collect();
    match matches.as_slice() {
        [one] => one["deviceId"]
            .as_str()
            .map(str::to_owned)
            .context("computer without an id"),
        [] if all.is_empty() => Err(anyhow::anyhow!(crate::computer_wait::NOT_CONNECTED)),
        [] => {
            let names: Vec<&str> = all.iter().filter_map(|c| c["name"].as_str()).collect();
            Err(anyhow::anyhow!(
                "The user has no computer named \"{wanted}\". Their computers: {}.",
                names.join(", ")
            ))
        }
        _ => Err(anyhow::anyhow!(
            "More than one computer is named \"{wanted}\"; pass device_id from list_attached_computers."
        )),
    }
}

/// The engine request for a computer tool call. Each call gets a new request
/// ID, so a retried delivery is recognized instead of running twice.
fn computer_request(name: &str, args: &Value, request_id: uuid::Uuid) -> Result<Value, String> {
    use zuse_protocol::computer_tasks::MAX_TIMEOUT_SECS;
    let timeout = match &args["timeout_seconds"] {
        Value::Null => Value::Null,
        value => json!(
            value
                .as_u64()
                .filter(|seconds| (1..=u64::from(MAX_TIMEOUT_SECS)).contains(seconds))
                .ok_or_else(|| format!(
                    "timeout_seconds must be between 1 and {MAX_TIMEOUT_SECS}"
                ))?
        ),
    };
    let text = |key: &str| {
        args[key]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("Specify {key}"))
    };
    Ok(match name {
        "list_computer_tasks" => json!({"action":"list"}),
        "list_attached_computers" => json!({"action":"computers"}),
        "computer_task_results" => json!({"action":"results"}),
        "run_on_computer" => {
            json!({"action":"command","device_id":args["device_id"].as_str().filter(|id| !id.trim().is_empty()),
            "command":text("command")?,"cwd":args["cwd"].as_str(),"request_id":request_id,
            "timeout_seconds":timeout})
        }
        _ => json!({"action":"run","task":text("task")?,"request_id":request_id,
            "timeout_seconds":timeout}),
    })
}

fn catalog() -> Vec<ToolDef> {
    let mut tools = vec![
        ToolDef {
            name: "request_secret",
            description: "Ask for a secret in a private masked card and execute exactly the approved operation. Never place secrets in chat or tool arguments. mode=https (default, requires url and method): one public HTTPS bearer request, returning only HTTP status. mode=command: run an absolute executable with args and absolute cwd, injecting the secret via stdin (exact bytes then EOF) or env (requires env_var). Use command mode for CLI authentication or saving configuration. The command can read/save/transmit the secret; saved files may be readable by the agent. All command output is discarded; only completion status is returned. timeout_seconds defaults to 60 (1-300).",
            input_schema: json!({"type":"object","additionalProperties":false,"required":["label","reason"],"properties":{
                "label":{"type":"string","minLength":1,"maxLength":200},"reason":{"type":"string","minLength":1,"maxLength":2000},
                "mode":{"type":"string","enum":["https","command"]},
                "url":{"type":"string","minLength":1,"maxLength":2048},"method":{"type":"string","enum":["GET","POST","PUT","PATCH","DELETE"]},"body":{"type":"string","maxLength":16000},
                "program":{"type":"string","minLength":1,"maxLength":2048},"args":{"type":"array","maxItems":128,"items":{"type":"string","maxLength":16000}},
                "cwd":{"type":"string","minLength":1,"maxLength":4096},"delivery":{"type":"string","enum":["stdin","env"]},
                "env_var":{"type":"string","minLength":1,"maxLength":128},"timeout_seconds":{"type":"integer","minimum":1,"maximum":300}
            }}),
        },
        ToolDef {
            name: "whoami",
            description: "Which chat and device this server speaks for, plus the engine's workspace mode. Call this first when you need to know your own chat id.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: "list_devices",
            description: "Devices in this workspace (the local engine's device is flagged). Chats and projects are hosted on a device. Not the user's own computers in a cloud chat: use list_attached_computers for those.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: "list_projects",
            description: "Projects: folders on specific devices. Filter by device (id or name); omit for all projects. Use ids when names or paths repeat.",
            input_schema: json!({ "type": "object", "properties": { "device": device_schema() } }),
        },
        ToolDef {
            name: "list_harnesses",
            description: "Agent harnesses (claude-code, codex, cursor, …) available on the chosen device. Omit device for the local engine.",
            input_schema: json!({ "type": "object", "properties": { "device": device_schema() } }),
        },
        ToolDef {
            name: "list_models",
            description: "Models a harness offers on the chosen device (local engine when omitted). Model ids are harness-specific strings; pass one to create_chat.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "harness": { "type": "string", "description": "Harness id, e.g. claude-code or codex." },
                    "device": device_schema()
                },
                "required": ["harness"]
            }),
        },
        ToolDef {
            name: "list_chats",
            description: "Chats with their project, host device, harness/model, live status, and last activity. Newest activity first.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Only chats in this project (id, path, or name)." },
                    "device": { "type": "string", "description": "Only chats hosted on this device (id or name)." },
                    "include_archived": { "type": "boolean", "default": false },
                    "parent": { "type": "string", "description": "Only chats created by this chat (id, prefix, or title) — e.g. your own id to list the chats you spawned." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 50 }
                }
            }),
        },
        ToolDef {
            name: "get_chat",
            description: "One chat's metadata, live status, and any question its agent is currently blocked on.",
            input_schema: chat_key_schema(json!({})),
        },
        ToolDef {
            name: "create_chat",
            description: "Create a standalone session visible in Sessions with kind chat, or a child with kind side. Omitted kind preserves the default: side with an origin/parent, standalone otherwise. A side chat cannot create chats. Select a project and/or device; catalogs are validated on that host. Optionally send a first prompt and wait for the reply. Returns the new chat id. For parallel delegation use create_chats, or leave wait=false on every launch and wait only after all chats have been started.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["chat", "side"], "description": "chat: standalone, no parent allowed. side: requires parent or origin. Omit for legacy defaults." },
                    "project": { "type": "string", "description": "Project id, path, or name. Belongs to a specific device; when device is supplied, search only there. Optional." },
                    "device": { "type": "string", "description": "Host device (id or name). With project, it must own that project. Without either, use the local engine." },
                    "parent": { "type": "string", "description": "Parent chat to record (id, prefix, or title). Defaults to the chat you are speaking from." },
                    "harness": { "type": "string", "description": "Harness id (see list_harnesses with the chosen device). Omitted: the Claude entry the device marks claudeDefault in list_harnesses (cliproxyapi on a device that uses CLIProxyAPI), else claude-code, else the first available harness." },
                    "model": { "type": "string", "description": "Model id from list_models on the chosen device for the chosen harness (the omitted-harness default above when harness is omitted). Omit for the harness default." },
                    "reasoning": { "type": "string", "description": "Reasoning level the model supports (e.g. low, medium, high, max)." },
                    "sandbox": { "type": "string", "enum": ["workspace-write", "auto", "danger-full-access"], "default": "workspace-write" },
                    "plan": { "type": "boolean", "default": false, "description": "Start in plan mode: the agent inspects and proposes without changing files." },
                    "title": { "type": "string", "description": "Sidebar title. Otherwise the engine titles it from the first exchange." },
                    "branch": { "type": "string", "description": "Branch label to record on the chat." },
                    "cwd": { "type": "string", "description": "Working directory override (an existing worktree path). Defaults to the project folder." },
                    "prompt": { "type": "string", "description": "First message to send right away." },
                    "wait": { "type": "boolean", "default": false, "description": "With prompt: block until the first turn finishes and return the reply." },
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600, "default": 600 }
                }
            }),
        },
        ToolDef {
            name: "read_chat",
            description: "Read a chat's transcript as plain messages (newest window by default). Tool calls are summarized. Use message_id for bounded pages of full saved visible parts as JSON text; use tool_part_id with message_id for full sidecar output. Follow nextOffset with content_offset. Hidden reasoning/state is never included in content pages.",
            input_schema: chat_key_schema(json!({
                "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 40, "description": "How many messages, counted from the newest." },
                "offset": { "type": "integer", "minimum": 0, "default": 0, "description": "Skip this many newest messages (paging backwards)." },
                "message_ids_only": { "type": "boolean", "default": false, "description": "Browse exact saved message ids, including continuation entries; uses limit and offset." },
                "message_id": { "type": "string", "description": "Exact saved message id for full-content paging." },
                "tool_part_id": { "type": "string", "description": "With message_id: page the full output of this tool part (including outputRef sidecars)." },
                "content_offset": { "type": "integer", "minimum": 0, "default": 0, "description": "UTF-8 byte cursor from nextOffset, independent of transcript offset." },
                "content_limit": { "type": "integer", "minimum": 4, "maximum": 8000, "default": 8000, "description": "Maximum content bytes per page; serialized replies are capped at 64000 bytes." },
                "include_reasoning": { "type": "boolean", "default": false },
                "include_tools": { "type": "boolean", "default": true }
            })),
        },
        ToolDef {
            name: "send_message",
            description: "Send a message to a chat. Messages are attributed to your chat. mode 'auto' starts a turn when the chat is idle, steers a running turn through its live mailbox (at the next supported input boundary without interrupting the agent). Use mode 'queue' only to explicitly hold a message for later. With wait=true, blocks until the turn finishes and returns the assistant's reply. For parallel work use send_messages, or send to all chats with wait=false before waiting.",
            input_schema: chat_key_schema(json!({
                "text": { "type": "string" },
                "mode": { "type": "string", "enum": ["auto", "run", "steer", "queue"], "default": "auto" },
                "wait": { "type": "boolean", "default": false },
                "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600, "default": 600 }
            })),
        },
        ToolDef {
            name: "wait_for_turn",
            description: "Block until a chat is no longer working: returns completed, awaitingInput (answer with respond_to_input), errored, or timedOut, with the newest assistant message.",
            input_schema: chat_key_schema(json!({
                "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600, "default": 600 }
            })),
        },
        ToolDef {
            name: "interrupt_chat",
            description: "Stop the chat's running turn.",
            input_schema: chat_key_schema(json!({})),
        },
        ToolDef {
            name: "respond_to_input",
            description: "Answer a question the chat's agent is blocked on (see get_chat / wait_for_turn pendingInput). Labels are the option strings, or free text for open questions.",
            input_schema: chat_key_schema(json!({
                "request_id": { "type": "string", "description": "The pending request id. Defaults to the chat's current pending question." },
                "answers": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "question_id": { "type": "string" },
                            "labels": { "type": "array", "items": { "type": "string" } }
                        },
                        "required": ["question_id", "labels"]
                    }
                }
            })),
        },
        ToolDef {
            name: "archive_chat",
            description: "Archive a chat (hide it from the active sidebar list); pass archived=false to restore. Use it to tidy up chats you created.",
            input_schema: chat_key_schema(json!({
                "archived": { "type": "boolean", "default": true }
            })),
        },
    ];
    for (name, single, description) in [
        (
            "create_chats",
            "create_chat",
            "Create multiple standalone or side chats concurrently (kind per request). Put each chat's prompt in its request to start all work together. Prefer this for parallel delegation, including harnesses that execute tool calls sequentially. Each request has create_chat arguments; wait defaults to false. Results preserve request order and include per-request errors; successful requests are not rolled back.",
        ),
        (
            "send_messages",
            "send_message",
            "Send messages to multiple independent chats concurrently. Prefer this to delegate parallel work to existing chats. Each request has send_message arguments; wait defaults to false. If wait=true, requests still run concurrently. Results preserve request order and include per-request errors; successful sends are not rolled back. Do not include dependent messages to the same chat.",
        ),
    ] {
        let item_schema = tools
            .iter()
            .find(|tool| tool.name == single)
            .unwrap()
            .input_schema
            .clone();
        tools.push(ToolDef {
            name, description,
            input_schema: json!({
                "type": "object",
                "properties": {"requests": {"type": "array", "minItems": 1, "maxItems": MAX_BATCH, "items": item_schema}},
                "required": ["requests"],
            }),
        });
    }
    for (name, description, properties, required) in [
        (
            "list_attached_computers",
            "List the user's own computers (their laptop or desktop) this chat can run commands on: role is primary for the computer the user is typing on (the default target) and secondary for their other computers. Includes deviceId, name (refer to computers by this name), platform, whether it is online, shell, OS user and default working directory (cwd). When the user syncs this chat into their local checkout of the repository on a computer, syncedCheckout is that folder and is its default working directory: it holds this chat's tracked files (one way, updated as you edit), so commands there (dev servers, containers, builds, tests) run against your changes. Edit files in this chat's own workspace, not in syncedCheckout. Not needed before run_on_computer, which takes a computer's name.",
            json!({}),
            json!([]),
        ),
        (
            "run_on_computer",
            "Run a command on the user's computer and wait for it, like a normal shell command. Omit computer to use the primary computer (the one the user is typing on). When the user names one of their computers (\"my Mac\", \"the build box\"), pass that name as computer; no need to list them first. Use another computer only when the user asked for it or the task can only be done there; never as a default or fallback. Without cwd, the command starts in the computer's default working directory: the chat's synced checkout when there is one (see list_attached_computers), else the user's home. The owner approves each command unless they already allowed this chat or that computer: this call waits for their decision and for the command to finish, then returns its output and exit status (or that it was denied or stopped). Long builds and tests can ask for up to 3600 seconds (default 600). If it returns while still waiting, call computer_task_results with its request_id. Never resubmit a request whose outcome is unknown.",
            json!({"computer":{"type":"string","description":"The computer's name as the user calls it (or as list_attached_computers shows it)"},
                "device_id":{"type":"string","description":"A deviceId from list_attached_computers, instead of computer"},
                "command":{"type":"string"},"cwd":{"type":"string"},
                "timeout_seconds":{"type":"integer","minimum":1,"maximum":zuse_protocol::computer_tasks::MAX_TIMEOUT_SECS}}),
            json!(["command"]),
        ),
        (
            "list_computer_tasks",
            "List online tasks offered by computers attached to this cloud chat. Each task has fixed executable arguments and a working directory selected on its host.",
            json!({}),
            json!([]),
        ),
        (
            "run_computer_task",
            "Request an offered task by UUID and wait for it. The owner approves it first; returns its output and status. Never automatically retry a submission after disconnect.",
            json!({"task":{"type":"string","format":"uuid"},
                "timeout_seconds":{"type":"integer","minimum":1,"maximum":zuse_protocol::computer_tasks::MAX_TIMEOUT_SECS}}),
            json!(["task"]),
        ),
        (
            "computer_task_results",
            "Read this chat's recent computer requests, newest first. state is pending (waiting for the owner), approved, running (output so far), finished, denied, cancelled or unknown (it may have run; never resubmit it). Pass request_id to wait for that request to finish and get its output.",
            json!({"request_id":{"type":"string","format":"uuid"}}),
            json!([]),
        ),
    ] {
        tools.push(ToolDef{name,description,input_schema:json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})});
    }
    for (name, description, properties, required) in [
        (
            "plugins_list",
            "List connected plugins for this agent's session, including hosted plugins and local MCP servers on this computer. The list is live: check it again before saying a plugin isn't connected, since the user may have just connected it.",
            json!({}),
            json!([]),
        ),
        (
            "plugins_search",
            "Search available plugin tools, hosted or local, by intent.",
            json!({"query":{"type":"string"}}),
            json!(["query"]),
        ),
        (
            "plugins_schema",
            "Read a plugin tool's argument schema before calling it.",
            json!({"address":{"type":"string"}}),
            json!(["address"]),
        ),
        (
            "plugins_call",
            "Call a connected plugin tool using its exact address and schema. Calls follow the session tool policy and are never automatically retried.",
            json!({"address":{"type":"string"},"arguments":{"type":"object"}}),
            json!(["address", "arguments"]),
        ),
    ] {
        tools.push(ToolDef{name,description,input_schema:json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})});
    }
    tools.extend(crate::simulators::definitions());
    for (name, description, properties, required) in [
        (
            "automation_catalog",
            "Discover this project's saved automations, capabilities, templates and a config example. Call this first whenever the user asks to create, change or suggest automations (scheduled tasks, Slack/GitHub triggers, webhooks). Uses your originating chat's project, or supply project when running from a terminal.",
            json!({"project":{"type":"string"}}),
            json!([]),
        ),
        (
            "automation_save",
            "Create or update a project automation. configJson is an AutomationConfig JSON object, using the example returned by automation_catalog. Save new automations with enabled:false so the user can review them on the Automations page, and ask before enabling one. Check triggers against the catalog's capabilities, ask for missing details (channel IDs, repositories, schedule), and only report success with the returned ID. Updating requires id and expectedRevision. Unsupported policy fields are rejected.",
            json!({"project":{"type":"string"},"configJson":{"type":"string"},"id":{"type":"string"},"expectedRevision":{"type":"integer","minimum":1}}),
            json!(["configJson"]),
        ),
        (
            "automation_run",
            "Run an enabled automation now. Reuse requestId when retrying the same request to avoid duplicate execution.",
            json!({"project":{"type":"string"},"id":{"type":"string"},"requestId":{"type":"string","minLength":1,"maxLength":200}}),
            json!(["id", "requestId"]),
        ),
        (
            "automation_runs",
            "Read the last 50 runs of a project automation, including session IDs, status and errors.",
            json!({"project":{"type":"string"},"id":{"type":"string"}}),
            json!(["id"]),
        ),
        (
            "automation_cancel",
            "Cancel one queued or active automation run in this project.",
            json!({"project":{"type":"string"},"id":{"type":"string"},"runId":{"type":"string"}}),
            json!(["id", "runId"]),
        ),
        (
            "automation_delete",
            "Delete a project automation. Cancel active runs first.",
            json!({"project":{"type":"string"},"id":{"type":"string"}}),
            json!(["id"]),
        ),
    ] {
        tools.push(ToolDef {name,description,input_schema:json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})});
    }
    tools.push(ToolDef {
        name: SHOW_VISUAL,
        description: SHOW_VISUAL_DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "script": {
                    "type": "string",
                    "description": "The Luau visual script: setup at the top level, ending with `return function() return ui.column { ... } end`."
                },
                "title": { "type": "string", "description": "Short name for the visual." },
                "assets": {
                    "type": "object",
                    "additionalProperties": { "type": "string" },
                    "description": "Files the script uses, by the name it uses them: { \"prism.glb\": \"models/prism.glb\", \"sky.hdr\": \"/tmp/sky.hdr\" }. Paths are on this machine, relative to your working directory. glTF models (.glb, or .gltf with everything embedded), PNG, JPEG, WebP, and Radiance .hdr images; at most 16 files, 8 MB each, 10 MB together."
                }
            },
            "required": ["script", "title"]
        }),
    });
    tools.push(ToolDef {
        name: PLUGINS_CONNECT,
        description: PLUGINS_CONNECT_DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "plugin": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 120,
                    "description": "The plugin's id or name, e.g. \"linear\" or \"Google Calendar\" (ids come from plugins_list or plugins_search)."
                },
                "reason": {
                    "type": "string",
                    "maxLength": 300,
                    "description": "One short sentence shown under the card: what connecting lets you do for the user. Optional."
                },
                "reconnect": {
                    "type": "boolean",
                    "description": "Ask the user to sign in again: the plugin is connected but your calls fail for lack of access. Optional."
                }
            },
            "required": ["plugin"],
            "additionalProperties": false
        }),
    });
    tools.push(ToolDef {
        name: SHOW_UI,
        description: show_ui_description(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "spec": {
                    "type": "string",
                    "description": "UI block spec text. Must define `root = Component(...)`."
                }
            },
            "required": ["spec"]
        }),
    });
    tools
}

/// Shows a UI block in the CALLING chat; offered only inside a chat, like
/// [`SHOW_VISUAL`].
const SHOW_UI: &str = "show_ui";

/// Shows a plugin's live connection card in the CALLING chat. Named with the
/// `plugins_` prefix so it is offered only inside a chat, like the gateway.
const PLUGINS_CONNECT: &str = "plugins_connect";

const PLUGINS_CONNECT_DESCRIPTION: &str = "\
Show a connection card for a Zuse plugin in this chat, below your reply. Use it when the user asks you \
to connect, reconnect or sign in to an app or MCP server, when they want to see or manage a connection, \
or when a plugin you need isn't connected (plugins_list doesn't have it, or a call fails for lack of \
access). The card is live: Connect when it isn't connected; Add account and Manage when it is. If it is \
connected but its calls fail with an auth or permission error (expired or revoked access), pass \
reconnect: true and the card asks the user to sign in again. The user signs in from the card in their \
own browser or a private form, so never ask them for passwords or API keys in chat; you never see \
credentials. Once they finish, the plugin's tools appear in plugins_list. Reply with one short line \
about what connecting enables; don't describe the card.";

/// The spec crate words the tool from its own catalogue, so the prompt and
/// the validator never drift.
fn show_ui_description() -> &'static str {
    static DESCRIPTION: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(zuse_ui_block::tool_description);
    DESCRIPTION.as_str()
}

/// Shows a page in the CALLING chat, so it is offered only to an agent that
/// Zuse launched (`ZUSE_CHAT_ID` set).
const SHOW_VISUAL: &str = "show_visual";

const SHOW_VISUAL_DESCRIPTION: &str = "\
Show an interactive visual (chart, table, dashboard, diagram, simulation, 3D view) inline in this \
chat, above your final text reply; call it before writing that reply. Use it when a visual says more \
than prose. The reader already sees it, so the reply should not announce, locate, or restate it: add \
only what the visual doesn't say.\n\
\n\
A visual is a Luau script (Lua 5.1 plus `+=`, `continue`, and `if` expressions). Zuse runs it in a \
sandbox (no I/O or network; math.random is seeded, so data is the same on every render) and renders \
what it returns with Zuse's own native interface. Build data and state at the top level, then return \
a view function. Zuse calls the view again after every handler, so handlers just assign to state:\n\
\n\
local s = ui.state { metric = \"p95\" }\n\
local data = { { region = \"us-east\", p95 = 182, p99 = 240 }, { region = \"eu-west\", p95 = 140, p99 = 210 } }\n\
return function()\n\
  return ui.column { gap = 16,\n\
    ui.text { \"Latency by region\", size = \"lg\", weight = 600 },\n\
    ui.tabs { options = { \"p95\", \"p99\" }, value = s.metric, on_change = function(v) s.metric = v end },\n\
    ui.chart { type = \"bar\", height = 220, unit = \"ms\",\n\
      x = ui.map(data, function(d) return d.region end),\n\
      series = { { name = s.metric, values = ui.map(data, function(d) return d[s.metric] end) } } },\n\
  }\n\
end\n\
\n\
Zuse runs the script before showing it (setup, render, every draw, and each tab, toggle, slider, and \
button once) and returns the first error with its line; fix it and call again.\n\
\n\
Nodes are props tables: children are the array part, strings are plain text, nil and false children \
are skipped, and lists of nodes flatten (so ui.map results can be children). Unknown props are errors.\n\
- ui.column { gap = 8, align = \"start|center|end\", ... }, ui.row { gap = 12, align, justify = \
\"start|center|end|between\", wrap = true, ... }, ui.grid { columns = 3, gap = 16, ... }. Any node \
takes width = px or grow = true inside a row (sliders, charts, tables, canvases, and scenes fill a \
row's spare width by default), and key = \"name\" to keep its hover or camera when the tree changes \
shape. A row or column with on_click = function() end is clickable; hover = true gives \
it the hover wash.\n\
- ui.text { \"plain \", ui.span { \"bold\", weight = 600, color = \"accent\", mono = true }, size = \
\"xs|sm|body|lg|xl|2xl\", weight = 400-700, color, mono, italic, align, truncate }, or ui.text \"string\".\n\
- ui.stat { value = \"182 ms\", label = \"p95 latency\", delta = \"-12%\", tone = \"success\" }: a headline \
figure over a muted label; tone colors the delta.\n\
- ui.table { columns = { \"Region\", { label = \"p95\", align = \"end\" } }, rows = { { \"us-east\", 182 }, \
... } }: laid out like a markdown table (bold header, hairline row rules), numbers right-aligned; cells \
are strings, numbers, or nodes.\n\
- ui.chart { type = \"bar|line|area|scatter\", height = 220, x = { labels }, series = { { name, values = \
{ ... }, color } }, stacked, horizontal (bar), min, max, unit = \"ms\", prefix = \"$\", decimals, legend }. \
Scatter series take points = { { x, y }, ... } (x_unit, x_decimals). Axes, gridlines, the legend, and a \
hover readout are built in.\n\
- ui.rule {} is a hairline divider; ui.space { size = 16 }; ui.link { label, url = \"https://...\" } \
opens like a chat link.\n\
- ui.image { asset = \"screenshot.png\", alt = \"what it shows\", height = 480 }: an image asset \
(PNG, JPEG, or WebP from show_visual's assets) shown upright at its own proportions, as wide as the \
column allows and at most height tall. Use it for screenshots and photos; never draw an image through \
a shader just to display it.\n\
- Controls: ui.tabs { options = { ... }, value, on_change = function(option) end }, ui.toggle { label, \
value = bool, on_change = function(on) end }, ui.slider { label, value, min, max, step, unit, on_change \
= function(n) end }, ui.button { label, on_click = function() end, primary = bool }.\n\
- ui.canvas { height = 240, draw = function(g, w, h, t) ... end, animate = bool, on_click = \
function(x, y) end }: 2D drawing in pixels, origin top-left, w = the reply column's width. \
g:line(x1, y1, x2, y2, { color, width, dash }), g:polyline(pts, { color, width }), g:polygon(pts, \
{ fill, stroke, width }), g:rect(x, y, w, h, { fill, stroke, radius }), g:circle(x, y, r, { fill, \
stroke }), g:arc(x, y, r, a0, a1, { color } or { fill, inner = radius } for pie and donut sectors; \
radians clockwise from 3 o'clock), g:text(x, y, str, { size, color, weight, align = \
\"start|center|end\", baseline = \"top|middle|bottom\", mono }). pts are { x1, y1, x2, y2, ... } or \
{ { x, y }, ... }. g.pointer is { x, y, down } while the pointer is over the canvas (draw hover \
effects with it); t is seconds, and animate = true redraws every frame while visible.\n\
- ui.scene { height = 320, draw = function(s, t) ... end, orbit = true, spin = 0.3 (turntable \
radians per second), camera = { yaw = 0.6, pitch = 0.45, zoom = 1 }, animate = bool }: real 3D, y up, \
rendered on the GPU with depth, soft shadows from a key light, and bloom. Zuse frames the camera on \
your geometry and the reader drags to orbit. Solids (box, sphere, cylinder, surface, mesh) take \
material props: roughness (0 mirror to 1 matte), metal (0-1), glow (emits its color and blooms; \
use for lamps, beams, highlights), glass = true (refracts what's behind it; ior = 1.5, dispersion \
= 0-1 splits it into a rainbow, as a prism does). Build real forms from several primitives (legs, \
tops, rims), not single boxes, and give materials so surfaces read as wood, metal, or glass. s:box { at = { x, y, z }, size = { w, h, d } or n, color }, s:sphere { at, radius, color }, \
s:cylinder { at (base center), radius, height, color }, s:surface { x = { min, max }, z = { min, max }, \
f = function(x, z) return y end or values = { { ... } }, detail = 32, colors = { \"chart1\", \"chart3\" } \
(a ramp by height), wire = bool }, s:mesh { vertices = { { x, y, z }, ... }, faces = { { 1, 2, 3 }, ... }, \
color }, s:line(a, b, { color, width }), s:path(points, { color, width }), s:point(at, { radius, \
color, hint = \"shown on hover\" }), s:label(at, text, { color, size }), s:grid { size = 10, step = 1 }, \
s:axes { size = 1, labels = { \"x\", \"y\", \"z\" } }. Physical colors may be \"#rrggbb\" in scenes \
(a material's own color: gold, glass, wood), and only there.\n\
- Assets: pass real files in show_visual's assets (name -> path) and scripts use them by name. \
s:model { asset = \"prism.glb\", at, rotate = { x, y, z } degrees, scale, fit = 2 (center it and size \
its longest side), color and material props override the model's own } draws a glTF model with its \
materials and textures. Solids take texture = \"wood.jpg\" (multiplied by color; mesh takes uvs = { { u, v \
}, ... } per vertex). s:environment { asset = \"studio.hdr\", intensity = 1, background = false } lights \
the scene from an equirectangular image (an HDR is best) that metal and glass reflect and glass bends; \
background = true also draws it behind the scene. s:sprite { at, size = 48 (pixels), color, glow = 1, \
asset = \"flare.png\" } adds a camera-facing light (a flare or glint; a soft round glow without an \
asset) that blooms. ui.shader takes textures = { \"rock.jpg\", ... } as iTexture0-iTexture3 \
(repeating, mipmapped). Find or make assets with your own tools (download, convert KTX2 or EXR to PNG \
or HDR) before calling.\n\
- ui.shader { height = 360, code = [[ GLSL ]], buffers = { [[ GLSL ]], ... }, inputs = { speed = \
s.speed }, blend = \"alpha|light|opaque\", bloom = 0-3, orbit = bool, spin, camera = { yaw, pitch, \
zoom }, animate = true }: GPU shaders for what geometry can't express: raymarched SDFs and \
fractals, light and optics (beams, refraction, dispersion), volumes, fluids, particles, generative \
art. Write each pass as on Shadertoy: void mainImage(out vec4 fragColor, in vec2 fragCoord), with \
iResolution (vec3: width and height in pixels, then the display's pixel density), iTime, \
iTimeDelta, iFrame, iMouse (pixels from the bottom-left; xy where the pointer is, zw where it went \
down while it's held, negative otherwise), iCamera (vec4 yaw, pitch, zoom, 0; orbit = true lets the reader drag \
it), every inputs name as a float (bind them to state so sliders and toggles drive the shader), \
iNoise (a tiling 256x256 random RGBA texture), and iChannel0-iChannel3 with iChannelResolution: \
buffers run first, in order, each into a float texture that every pass reads as iChannel<i> (an \
earlier buffer's current frame; a buffer's own previous frame), for multi-pass work like blur, \
trails, accumulation, and simulation. The shader sits on the chat, never in a box: don't paint a \
background, vignette, or floor color. By default (blend = \"light\") the output is emitted light: \
brightness is opacity and black is clear, right for beams, glows, sparks, and light through glass. \
For solid shaded objects (fractals, SDF bodies) set blend = \"alpha\" and write alpha 0 where the ray \
misses. bloom = 0.6-1.5 adds a soft glow around bright light. \
The width varies with the reader (a phone is about 350px wide, often narrower than the shader is \
tall): scale the scene by min(iResolution.x, iResolution.y), not one axis, and keep the subject \
centered with room on both sides, so it fits and stays centered at any aspect. \
GLSL errors come back with the pass and line number.\n\
- Helpers: ui.scale(d0, d1, r0, r1) returns a mapping function; ui.ticks(lo, hi, n); ui.fmt(n, { unit, \
prefix, decimals }) groups digits; ui.map(list, function(v, i) end); ui.range(a, b, step); ui.clamp; \
ui.lerp; ui.series(i) is \"chart<i>\"; ui.color(token, alpha); ui.mix(a, b, t). print(...) output comes \
back to you.\n\
\n\
Colors are theme tokens, never hex or color names (except scene materials): text; muted (labels, axes, captions); faint \
(tertiary notes); accent (the one thing to notice); on-accent (text on an accent mark); success, \
warning, danger (status only); border (hairlines, gridlines); chart1, chart2, chart3, chart4, \
chart5, chart6 (series, in order; \
chart1 is the accent). They follow the reader's theme, light or dark, on frosted glass or an opaque \
surface, so never assume a background color.\n\
\n\
Style, enforced: layout nodes have no fill, border, shadow, padding, or font props. A visual is part \
of the reply, not a widget, so lay content directly on the chat with type, spacing, and alignment: no \
cards, tiles, boxed panels, banners, or canvas backgrounds. Stats are a row of plain ui.stat figures; \
a chart is a plain heading, then the chart; separate sections with gap or one ui.rule. Text renders \
in Zuse's interface font at the reader's text size: body for most text, sm and xs for labels and \
notes, lg and xl for headings, 2xl for a headline figure. The width is the reply column (about 720px, \
as narrow as 360px), so lay out fluidly with grow, wrap, and grid, and give charts, canvases, and \
scenes heights of 160-420px.";

/// Read `show_visual`'s asset files (paths relative to the agent's working
/// directory), base64-encoded by name for the engine.
async fn read_visual_assets(
    assets: &std::collections::BTreeMap<String, String>,
) -> anyhow::Result<serde_json::Map<String, Value>> {
    use base64::Engine as _;
    use zuse_protocol::{
        VISUAL_MAX_ASSET_BYTES as MAX_ASSET_BYTES, VISUAL_MAX_ASSETS as MAX_ASSETS,
        VISUAL_MAX_TOTAL_ASSET_BYTES as MAX_TOTAL_ASSET_BYTES,
        valid_visual_asset_name as valid_name,
    };
    anyhow::ensure!(
        assets.len() <= MAX_ASSETS,
        "a visual takes at most {MAX_ASSETS} assets"
    );
    let mut out = serde_json::Map::new();
    let mut total = 0;
    let mut seen = std::collections::HashSet::new();
    for (name, path) in assets {
        anyhow::ensure!(
            valid_name(name),
            "asset name '{name}' must be a plain file name (letters, digits, '.', '-', '_')"
        );
        // Stored as files, and file systems often ignore case.
        anyhow::ensure!(
            seen.insert(name.to_ascii_lowercase()),
            "asset names must differ by more than case ('{name}')"
        );
        let metadata = tokio::fs::metadata(path)
            .await
            .with_context(|| format!("asset '{name}': can't read {path}"))?;
        anyhow::ensure!(metadata.is_file(), "asset '{name}': {path} is not a file");
        anyhow::ensure!(
            metadata.len() <= MAX_ASSET_BYTES as u64,
            "asset '{name}' is over {} MB",
            MAX_ASSET_BYTES / (1024 * 1024)
        );
        // Bounded however the file changes (or lies about its size).
        let mut bytes = Vec::new();
        {
            use tokio::io::AsyncReadExt as _;
            tokio::fs::File::open(path)
                .await
                .with_context(|| format!("asset '{name}': can't read {path}"))?
                .take(MAX_ASSET_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .await
                .with_context(|| format!("asset '{name}': can't read {path}"))?;
        }
        anyhow::ensure!(
            bytes.len() <= MAX_ASSET_BYTES,
            "asset '{name}' is over {} MB",
            MAX_ASSET_BYTES / (1024 * 1024)
        );
        total += bytes.len();
        anyhow::ensure!(
            total <= MAX_TOTAL_ASSET_BYTES,
            "a visual's assets total at most {} MB",
            MAX_TOTAL_ASSET_BYTES / (1024 * 1024)
        );
        out.insert(
            name.clone(),
            Value::String(base64::engine::general_purpose::STANDARD.encode(bytes)),
        );
    }
    Ok(out)
}

// ---- argument shapes ---------------------------------------------------------

#[derive(Deserialize)]
struct ShowUiArgs {
    spec: String,
}

#[derive(Deserialize)]
struct PluginsConnectArgs {
    plugin: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    reconnect: bool,
}

/// The one-component spec a `plugins_connect` call shows. Strings are
/// written as JSON literals, which the spec language reads verbatim.
fn connect_spec(args: &PluginsConnectArgs) -> anyhow::Result<String> {
    let plugin = args.plugin.trim();
    if plugin.is_empty() {
        anyhow::bail!("plugin is required: pass its id or name, e.g. \"linear\".");
    }
    let quote = |text: &str| serde_json::to_string(text).expect("strings serialize");
    let reason = args
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|reason| !reason.is_empty());
    Ok(match (reason, args.reconnect) {
        (Some(reason), false) => format!("root = Connect({}, {})", quote(plugin), quote(reason)),
        (reason, true) => format!(
            "root = Connect({}, {}, true)",
            quote(plugin),
            reason.map_or_else(|| "null".to_owned(), quote)
        ),
        (None, false) => format!("root = Connect({})", quote(plugin)),
    })
}

#[derive(Deserialize)]
struct ShowVisualArgs {
    script: String,
    title: String,
    #[serde(default)]
    assets: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct BatchArgs {
    requests: Vec<Value>,
}

#[derive(Deserialize)]
struct ChatArgs {
    chat: String,
}

#[derive(Deserialize)]
struct ListModelsArgs {
    harness: String,
    device: Option<String>,
}

#[derive(Deserialize, Default)]
struct ListChatsArgs {
    project: Option<String>,
    device: Option<String>,
    #[serde(default)]
    include_archived: bool,
    parent: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum ChatKind {
    Chat,
    Side,
}

#[derive(Deserialize, Default)]
struct DeviceArgs {
    device: Option<String>,
}

/// Messages already in the transcript before a send. Replies are matched by
/// id, not by time: `createdAt` is stamped on the host's clock, which can run
/// behind the caller's when the chat lives on another device.
#[derive(Clone, Default)]
struct TurnStart {
    message_ids: Vec<String>,
}

#[derive(Clone)]
struct PendingTurn {
    baseline: Option<Session>,
    start: TurnStart,
}

#[derive(Deserialize, Default)]
struct CreateChatArgs {
    kind: Option<ChatKind>,
    project: Option<String>,
    device: Option<String>,
    parent: Option<String>,
    harness: Option<String>,
    model: Option<String>,
    reasoning: Option<String>,
    sandbox: Option<String>,
    #[serde(default)]
    plan: bool,
    title: Option<String>,
    branch: Option<String>,
    cwd: Option<String>,
    prompt: Option<String>,
    #[serde(default)]
    wait: bool,
    timeout_secs: Option<u64>,
}

/// Borrow all visible fields, including arbitrarily large tool output.
struct VisibleMessage<'a>(&'a zuse_doc::SessionMessageEntry);
struct VisibleParts<'a>(&'a [zuse_doc::MessagePart]);
impl Serialize for VisibleParts<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(None)?;
        for part in self.0 {
            if !matches!(
                part,
                zuse_doc::MessagePart::Reasoning { .. }
                    | zuse_doc::MessagePart::AgentContext { .. }
                    | zuse_doc::MessagePart::MessageSource { .. }
            ) {
                seq.serialize_element(part)?;
            }
        }
        seq.end()
    }
}
impl Serialize for VisibleMessage<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let entry = self.0;
        let mut value = serializer.serialize_struct("VisibleMessage", 5)?;
        // Keep a stable field order for byte cursors.
        value.serialize_field("continuationOf", &entry.continuation_of)?;
        value.serialize_field("id", &entry.id)?;
        value.serialize_field("parts", &VisibleParts(&entry.parts))?;
        value.serialize_field("role", &entry.role)?;
        value.serialize_field("status", &entry.status)?;
        value.end()
    }
}

struct ContentRange {
    position: usize,
    offset: usize,
    end: usize,
    bytes: Vec<u8>,
}
impl std::io::Write for ContentRange {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let start = self.offset.saturating_sub(self.position).min(bytes.len());
        let end = self.end.saturating_sub(self.position).min(bytes.len());
        if start < end {
            self.bytes.extend_from_slice(&bytes[start..end]);
        }
        self.position += bytes.len();
        if self.position >= self.end {
            return Err(std::io::ErrorKind::Other.into());
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn visible_message_page(
    entry: &zuse_doc::SessionMessageEntry,
    offset: usize,
    limit: usize,
) -> anyhow::Result<Value> {
    let visible = VisibleMessage(entry);
    // Exact totalBytes is retained without building a full string. Only the
    // range pass stores bytes, and it stops at the end of the requested page.
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut total = Count(0);
    serde_json::to_writer(&mut total, &visible)?;
    anyhow::ensure!(
        offset <= total.0,
        "invalid content_offset; use the previous page's nextOffset"
    );
    let mut range = ContentRange {
        position: 0,
        offset,
        end: offset.saturating_add(limit.clamp(4, 8000)).min(total.0),
        bytes: Vec::new(),
    };
    let result = serde_json::to_writer(&mut range, &visible);
    if range.position < range.end {
        result?;
    }
    // Reject a cursor inside a scalar and trim only an incomplete trailing one.
    let content = match std::str::from_utf8(&range.bytes) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() => {
            std::str::from_utf8(&range.bytes[..error.valid_up_to()])?
        }
        Err(_) => anyhow::bail!("invalid content_offset; use the previous page's nextOffset"),
    };
    let end = offset + content.len();
    bounded_content_reply(json!({"content":content,"offset":offset,"nextOffset":end,
        "totalBytes":total.0,"done":end == total.0}))
}

/// Content cursors address UTF-8 bytes of saved visible JSON (or tool output).
/// Returning JSON text lets a single arbitrarily large part be read intact
/// across pages without exposing private reasoning fields.
fn content_page(content: &str, offset: usize, limit: usize) -> anyhow::Result<Value> {
    anyhow::ensure!(
        offset <= content.len() && content.is_char_boundary(offset),
        "invalid content_offset; use the previous page's nextOffset"
    );
    let mut end = offset
        .saturating_add(limit.clamp(4, 8000))
        .min(content.len());
    while !content.is_char_boundary(end) {
        end -= 1;
    }
    bounded_content_reply(json!({
        "content": &content[offset..end], "offset":offset, "nextOffset":end,
        "totalBytes":content.len(), "done":end == content.len()
    }))
}

fn bounded_content_reply(reply: Value) -> anyhow::Result<Value> {
    anyhow::ensure!(
        serde_json::to_vec(&reply)?.len() <= 64_000,
        "content page exceeded the serialized reply limit; reduce content_limit"
    );
    Ok(reply)
}

#[derive(Deserialize)]
struct ReadChatArgs {
    chat: String,
    message_id: Option<String>,
    #[serde(default)]
    message_ids_only: bool,
    tool_part_id: Option<String>,
    #[serde(default)]
    content_offset: usize,
    content_limit: Option<usize>,
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    include_reasoning: bool,
    include_tools: Option<bool>,
}

#[derive(Deserialize)]
struct SendArgs {
    chat: String,
    text: String,
    mode: Option<String>,
    #[serde(default)]
    wait: bool,
    timeout_secs: Option<u64>,
}

#[derive(Deserialize)]
struct WaitArgs {
    chat: String,
    timeout_secs: Option<u64>,
}

#[derive(Deserialize)]
struct ArchiveArgs {
    chat: String,
    archived: Option<bool>,
}

#[derive(Deserialize)]
struct RespondArgs {
    chat: String,
    request_id: Option<String>,
    #[serde(default)]
    answers: Vec<AnswerArg>,
}

#[derive(Deserialize)]
struct AnswerArg {
    question_id: String,
    labels: Vec<String>,
}

fn parse<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("invalid arguments: {e}"))
}

fn wait_duration(secs: Option<u64>) -> Duration {
    secs.map(Duration::from_secs)
        .unwrap_or(DEFAULT_WAIT)
        .min(MAX_WAIT)
}

#[cfg(test)]
fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

fn parse_enum<T: serde::de::DeserializeOwned>(what: &str, raw: &str) -> Result<T, String> {
    serde_json::from_value(Value::String(raw.trim().to_owned()))
        .map_err(|_| format!("unknown {what}: {raw:?}"))
}

// ---- summaries ---------------------------------------------------------------

/// Live posture of one chat as the tools report it.
fn status_of(session: Option<&Session>) -> (String, Option<i64>) {
    let Some(session) = session else {
        return ("idle".into(), None);
    };
    let age = chrono::Utc::now() - session.updated_at;
    let stale = age > SESSION_STALE;
    let label = match session.status {
        SessionStatus::Working if stale => "working (stale — host may be offline)",
        SessionStatus::Working => "working",
        SessionStatus::AwaitingInput => "awaitingInput",
        SessionStatus::Errored => "errored",
        SessionStatus::Idle => "idle",
    };
    (label.into(), Some(age.num_seconds().max(0)))
}

fn summarize_chat(chat: &Chat, spaces: &[Space], sessions: &[Session]) -> Value {
    let space = chat
        .space_id
        .as_deref()
        .and_then(|id| spaces.iter().find(|s| s.id == id));
    let session = session_for(sessions, chat);
    let (status, status_age) = status_of(session.as_ref());
    json!({
        "id": chat.id,
        "title": chat.title,
        "project": space.map(|s| json!({
            "id": s.id,
            "name": s.display_name(),
            "path": s.path,
        })),
        "deviceId": chat.device_id,
        "cwd": chat.cwd.clone().or_else(|| space.map(|s| s.path.clone())),
        "branch": chat.branch,
        "harness": chat.config.as_ref().map(|c| c.harness),
        "model": chat.config.as_ref().and_then(|c| c.model.clone()),
        "reasoning": chat.config.as_ref().and_then(|c| c.reasoning),
        "archived": chat.archived,
        "parentChatId": chat.parent_chat_id,
        "status": status,
        "statusAgeSecs": status_age,
        "lastMessageAt": chat.last_message_at,
        "lastMessagePreview": chat.last_message_preview,
        "createdAt": chat.created_at,
    })
}

fn last_pending_input(messages: &[RenderedMessage]) -> Option<Value> {
    messages.iter().rev().find_map(|m| m.pending_input.clone())
}

// ---- dispatch ----------------------------------------------------------------

impl Tools {
    pub fn new(zuse: Arc<Zuse>) -> Self {
        Self {
            zuse,
            cloud_computers: false,
            machine_setup: false,
            pending_turns: Default::default(),
        }
    }

    pub fn with_cloud_computers(mut self, cloud_computers: bool) -> Self {
        self.cloud_computers = cloud_computers;
        self
    }

    pub fn with_machine_setup(mut self, machine_setup: bool) -> Self {
        self.machine_setup = machine_setup;
        self
    }

    /// The `tools/list` entries. In a cloud chat the computer tools are
    /// marked to load up front, so "run this on my Mac" is one tool call
    /// rather than a tool search first.
    pub fn listing(&self) -> Vec<Value> {
        self.list()
            .into_iter()
            .map(|tool| {
                let up_front = (self.cloud_computers
                    && matches!(tool.name, "run_on_computer" | "list_attached_computers"))
                    || crate::machine_setup::NAMES.contains(&tool.name);
                let mut entry = serde_json::to_value(&tool).unwrap_or_default();
                if up_front {
                    entry["_meta"] = json!({"anthropic/alwaysLoad": true});
                }
                entry
            })
            .collect()
    }

    pub fn list(&self) -> Vec<ToolDef> {
        let in_chat = self.zuse.origin().chat_id.is_some();
        let mut all = catalog();
        if self.cloud_computers && in_chat {
            all.extend(crate::cloud_agent::definitions());
            all.retain(|t| {
                !matches!(
                    t.name,
                    "create_chat"
                        | "create_chats"
                        | "send_message"
                        | "send_messages"
                        | "interrupt_chat"
                        | "respond_to_input"
                        | "archive_chat"
                        | "wait_for_turn"
                )
            });
        }
        for (name, description) in [
            ("zapper_command", zapper_command_description()),
            (
                "zapper_files",
                "Read this Zapper's versioned files (rules, notes, digest, reports) with their current versions. Supply zapperId and optional history, or zapperId and path to read one file, including the read-only guides under guide/.",
            ),
            (
                "zapper_events",
                "Read thread reports and blockers still waiting for zapper_acknowledge. Supply zapperId; add history: true to also list events already acknowledged.",
            ),
            (
                "zapper_issue",
                "Read one issue in full, including its whole description and older activity: supply zapperId and issueId (or its code, such as ZAP-3). Supply only zapperId for a compact list of open issues (code, id, title, status, owner, newest thread, pull request count, last update) with threads and open decisions; add closed: true to list closed issues too, or full: true for the whole board with each open issue's recent activity.",
            ),
            (
                "zapper_acknowledge",
                "Acknowledge handled thread reports. Supply zapperId and eventIds; unresolved human decisions remain separate.",
            ),
        ] {
            all.push(ToolDef {
                name,
                description,
                input_schema: if name=="zapper_command" {zapper_command_schema()}else if name=="zapper_issue" {json!({"type":"object","properties":{"zapperId":{"type":"string"},"issueId":{"type":"string"},"closed":{"type":"boolean","description":"Without issueId: list closed issues too."},"full":{"type":"boolean","description":"Without issueId: the whole board, every issue with its recent activity, instead of the compact list."}},"required":["zapperId"]})}else if name=="zapper_events" {json!({"type":"object","properties":{"zapperId":{"type":"string"},"history":{"type":"boolean","description":"Also list events already acknowledged."}},"required":["zapperId"]})}else{json!({"type":"object","properties":{"zapperId":{"type":"string"},"history":{"type":"boolean"},"path":{"type":"string"},"eventIds":{"type":"array","items":{"type":"string"}}},"required":["zapperId"]})},
            });
        }
        if self.cloud_computers && in_chat {
            all.extend(crate::publications::definitions());
        }
        all.extend(crate::machine_setup::definitions());
        let machine_setup = in_chat && self.machine_setup;
        all.into_iter()
            .filter(|tool| {
                if crate::machine_setup::NAMES.contains(&tool.name) {
                    return machine_setup && !self.zuse.is_coordinator();
                }
                (in_chat
                    || (tool.name != "request_secret"
                        && tool.name != SHOW_VISUAL
                        && tool.name != SHOW_UI
                        && !tool.name.starts_with("plugins_")
                        && !tool.name.starts_with("device_")))
                    && (!self.zuse.is_coordinator() || coordinator_tool(tool.name))
                    && (!zapper_tool(tool.name)
                        || self.zuse.is_coordinator()
                        || (self.zuse.is_zapper_worker() && tool.name == "zapper_command"))
            })
            .collect()
    }

    pub fn has(&self, name: &str) -> bool {
        let name = renamed(name);
        self.list().iter().any(|t| t.name == name)
    }

    /// `Ok` is the tool's structured result; `Err` is a message the model
    /// should read (surfaced as `isError`, never as a protocol error).
    pub async fn call(&self, name: &str, args: Value) -> Result<Value, String> {
        if self.zuse.is_coordinator() && !coordinator_tool(name) {
            return Err("a Zapper delegates repository work to threads; use zapper_command".into());
        }
        if matches!(name, crate::cloud_agent::SINGLE | crate::cloud_agent::BATCH) {
            if !self.cloud_computers || !self.has(name) {
                return Err("Cloud orchestration requires a cloud chat".into());
            }
            return crate::cloud_agent::call(self.zuse.clone(), name, args)
                .await
                .map_err(|e| format!("{e:#}"));
        }
        let result = match name {
            "list_previews" => {
                if !self.has(name) {
                    return Err("Preview tools require a cloud chat".into());
                }
                let settings = self
                    .zuse
                    .call_once(zuse_rpc::methods::LIST_PREVIEWS, json!({}))
                    .await;
                match settings {
                    Ok(mut settings) => {
                        let live = self
                            .zuse
                            .snapshot(
                                zuse_rpc::methods::WATCH_PREVIEWS,
                                json!({"chatId":self.zuse.origin().chat_id}),
                            )
                            .await;
                        match live {
                            Ok(live) => {
                                settings["discovered"] = live["services"].clone();
                                Ok(settings)
                            }
                            Err(error) => Err(error),
                        }
                    }
                    Err(error) => Err(error),
                }
            }

            "configure_preview" | "publish_output" | "list_publications" | "unpublish_output" => {
                if !self.has(name) {
                    return Err("Publishing requires a cloud chat".into());
                }
                let method = match name {
                    "configure_preview" => zuse_rpc::methods::CONFIGURE_PREVIEW,
                    "publish_output" => zuse_rpc::methods::PUBLISH_OUTPUT,
                    "list_publications" => zuse_rpc::methods::LIST_PUBLICATIONS,
                    _ => zuse_rpc::methods::UNPUBLISH_OUTPUT,
                };
                self.zuse.call_once(method, args).await
            }
            "request_secret" => {
                let chat = self
                    .zuse
                    .origin()
                    .chat_id
                    .as_deref()
                    .ok_or("Private secrets require an originating chat")?;
                self.zuse.call_once(zuse_rpc::methods::REQUEST_PRIVATE_OPERATION, json!({"chatId":chat,"targetDeviceId":self.zuse.origin().device_id,"operation":args})).await
            }
            "zapper_command" => self.zapper_command(args).await,
            "zapper_files" => {
                self.zuse
                    .control(zuse_protocol::control::ZAPPER_FILES, args)
                    .await
            }
            "zapper_events" => {
                let (args, history) = events_request(args);
                self.zuse
                    .control(zuse_protocol::control::ZAPPER_EVENTS, args)
                    .await
                    .map(|events| zuse_protocol::zappers::pending_events(events, history))
            }
            "zapper_issue" => {
                let (args, list) = issue_request(args);
                self.zuse
                    .control(zuse_protocol::control::ZAPPER_ISSUE, args)
                    .await
                    .map(|reply| issue_reply(reply, list))
            }
            "zapper_acknowledge" => {
                self.zuse
                    .control(zuse_protocol::control::ACK_ZAPPER_EVENTS, args)
                    .await
            }
            PLUGINS_CONNECT => self.plugins_connect(parse(args)?).await,
            crate::machine_setup::GET
            | crate::machine_setup::PROPOSE
            | crate::machine_setup::TEST => {
                if !self.has(name) {
                    return Err(
                        "Image tools only work in a setup chat started from Settings → Machine."
                            .into(),
                    );
                }
                self.machine_setup_tool(name, args).await
            }
            "list_computer_tasks"
            | "run_computer_task"
            | "computer_task_results"
            | "list_attached_computers"
            | "run_on_computer" => {
                let chat = self
                    .zuse
                    .origin()
                    .chat_id
                    .as_deref()
                    .ok_or_else(|| "Computer tasks require an originating chat".to_owned())?;
                self.computer_tool(chat, name, args).await
            }
            "plugins_list" | "plugins_search" | "plugins_schema" | "plugins_call" => {
                self.plugin_tool(name, args).await
            }
            "device_list" | "device_open" | "device_close" | "device_screenshot"
            | "device_input" => self.device_tool(name, args).await,
            "automation_catalog" | "automation_save" | "automation_run" | "automation_runs"
            | "automation_cancel" | "automation_delete" => self.automation_tool(name, args).await,
            "whoami" => self.whoami().await,
            "list_devices" => self.list_devices().await,
            "list_projects" => self.list_projects(parse(args)?).await,
            "list_harnesses" => self.list_harnesses(parse(args)?).await,
            "list_models" => self.list_models(parse(args)?).await,
            "list_chats" => self.list_chats(parse(args)?).await,
            "get_chat" => self.get_chat(parse(args)?).await,
            "create_chat" => self.create_chat(parse(args)?).await,
            "create_chats" => self.batch(parse(args)?, true).await,
            "send_messages" => self.batch(parse(args)?, false).await,
            "read_chat" => self.read_chat(parse(args)?).await,
            "send_message" => self.send_message(parse(args)?).await,
            "wait_for_turn" => self.wait_for_turn(parse(args)?).await,
            "interrupt_chat" => self.interrupt_chat(parse(args)?).await,
            "respond_to_input" => self.respond_to_input(parse(args)?).await,
            "archive_chat" => self.archive_chat(parse(args)?).await,
            SHOW_VISUAL => self.show_visual(parse(args)?).await,
            SHOW_UI => self.show_ui(parse(args)?).await,
            other => return Err(format!("unknown tool: {other}")),
        };
        result.map_err(|e| format!("{e:#}"))
    }

    /// Computer tools. A command waits, like any tool call, until the owner
    /// decided and it finished, so its output returns in this same call.
    async fn computer_tool(&self, chat: &str, name: &str, args: Value) -> anyhow::Result<Value> {
        use crate::computer_wait;
        let call = |request: Value| async move {
            self.zuse
                .call_once(
                    zuse_protocol::computer_tasks::METHOD,
                    json!({"chatId":chat,"request":request}),
                )
                .await
                .map_err(computer_wait::explain)
        };
        // Reads may reconnect; only submissions must never be replayed. A
        // held read is answered once `id` settles (see `computer_wait::wait`).
        let results = |id: String| {
            move |hold: Option<std::time::Duration>| {
                let request = match hold {
                    Some(hold) => json!({"action":"wait","request_id":id,
                        "wait_ms":u32::try_from(hold.as_millis()).unwrap_or(u32::MAX)}),
                    None => json!({"action":"results"}),
                };
                async move {
                    self.zuse
                        .call(
                            zuse_protocol::computer_tasks::METHOD,
                            json!({"chatId":chat,"request":request}),
                        )
                        .await
                        .map_err(computer_wait::explain)
                }
            }
        };
        if name == "computer_task_results"
            && let Some(id) = args["request_id"].as_str().filter(|id| !id.is_empty())
        {
            return computer_wait::wait(
                id,
                results(id.to_owned()),
                computer_wait::POLL,
                computer_wait::budget(None),
            )
            .await;
        }
        let mut args = args;
        if name == "run_on_computer"
            && args["device_id"]
                .as_str()
                .is_none_or(|id| id.trim().is_empty())
            && let Some(wanted) = args["computer"].as_str().filter(|n| !n.trim().is_empty())
        {
            let computers = call(json!({"action":"computers"})).await?;
            args["device_id"] = json!(computer_named(&computers, wanted)?);
        }
        let request =
            computer_request(name, &args, uuid::Uuid::new_v4()).map_err(|e| anyhow::anyhow!(e))?;
        let created = call(request).await?;
        match name {
            "run_on_computer" | "run_computer_task" => {
                let id = created["id"]
                    .as_str()
                    .context("computer request without an id")?
                    .to_owned();
                computer_wait::wait(
                    &id,
                    results(id.clone()),
                    computer_wait::POLL,
                    computer_wait::budget(args["timeout_seconds"].as_u64()),
                )
                .await
            }
            "list_attached_computers"
                if created
                    .as_array()
                    .is_some_and(|computers| !computers.iter().any(|c| c["online"] == true)) =>
            {
                Ok(json!({"computers":created,"note":computer_wait::NOT_CONNECTED}))
            }
            _ => Ok(created),
        }
    }

    /// Agents get a compact result (new revision, the changed entity and a
    /// one-line summary); `fullState: true` returns the whole Zapper as before.
    async fn zapper_command(&self, mut args: Value) -> anyhow::Result<Value> {
        let full_state = args
            .as_object_mut()
            .and_then(|o| o.remove("fullState"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let result = self
            .zuse
            .control(zuse_protocol::control::ZAPPER_COMMAND, args.clone())
            .await?;
        Ok(if full_state {
            result
        } else {
            compact_command_result(&args, result)
        })
    }

    async fn device_tool(&self, name: &str, arguments: Value) -> anyhow::Result<Value> {
        let origin = self.zuse.origin();
        let chat = origin
            .chat_id
            .as_deref()
            .context("Device tools require an originating chat")?;
        self.zuse.call_once(zuse_rpc::methods::SIMULATOR_TOOL, json!({"chatId":chat,"targetDeviceId":origin.device_id,"name":name,"arguments":arguments})).await
    }

    async fn automation_tool(&self, name: &str, args: Value) -> anyhow::Result<Value> {
        use zuse_protocol::automation as a;
        let origin = if let Some(id) = self.zuse.origin().chat_id.as_deref() {
            Some(self.zuse.resolve_chat(id).await?)
        } else {
            None
        };
        let space = if let Some(origin) = &origin {
            anyhow::ensure!(
                origin.parent_chat_id.is_none(),
                "Side chats cannot administer persistent automations. Ask the parent chat to do this."
            );
            let project = origin
                .space_id
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("Automations require a project session"))?;
            let space = self.zuse.resolve_space(project).await?;
            if let Some(requested) = args["project"].as_str() {
                anyhow::ensure!(
                    self.zuse.resolve_space(requested).await?.id == space.id,
                    "Automations must belong to your current project"
                );
            }
            space
        } else {
            self.zuse
                .resolve_space(args["project"].as_str().ok_or_else(|| {
                    anyhow::anyhow!("project is required outside an agent session")
                })?)
                .await?
        };
        let route = |mut params: Value| {
            params["targetDeviceId"] = json!(space.device_id);
            params
        };
        if name == "automation_catalog" {
            let rows = self
                .zuse
                .call(a::LIST, route(json!({"projectId":space.id})))
                .await?;
            let capabilities = self.zuse.call(a::CAPABILITIES, route(json!({}))).await?;
            let templates = self.zuse.call(a::TEMPLATES, route(json!({}))).await?;
            let agent = origin
                .as_ref()
                .and_then(|c| c.config.clone())
                .unwrap_or(ChatConfig {
                    plan: false,
                    harness: HarnessId::ClaudeCode,
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                });
            return Ok(
                json!({"projectId":space.id,"automations":rows,"capabilities":capabilities,"templates":templates,
                "configExample":a::AutomationConfig {project_id:space.id,name:"Daily review".into(),description:String::new(),enabled:false,triggers:vec![a::AutomationTrigger::Schedule {cron:"0 9 * * MON-FRI".into(),timezone:"UTC".into(),once_at:None}],action:a::AutomationAction::CodeScan,session_id:None,prompt:"Review recent commits for bugs. Report findings without changing files.".into(),agent,queue:Default::default(),rate_limit:Default::default(),notifications:vec![],cloud_machine:None}}),
            );
        }
        let id = args["id"].as_str();
        if let Some(id) = id {
            let existing: a::Automation =
                serde_json::from_value(self.zuse.call(a::GET, route(json!({"id":id}))).await?)?;
            anyhow::ensure!(
                existing.config.project_id == space.id,
                "Automation belongs to another project"
            );
        } else {
            anyhow::ensure!(name == "automation_save", "id is required");
        }
        let (method, params) = match name {
            "automation_save" => {
                let config: a::AutomationConfig = serde_json::from_str(
                    args["configJson"]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("configJson is required"))?,
                )?;
                anyhow::ensure!(
                    config.project_id == space.id,
                    "Automation must belong to the current project"
                );
                (
                    a::SAVE,
                    json!({"id":id,"expectedRevision":args["expectedRevision"],"config":config}),
                )
            }
            "automation_run" => (a::RUN, json!({"id":id,"requestId":args["requestId"]})),
            "automation_runs" => (a::RUNS, json!({"id":id,"limit":50})),
            "automation_delete" => (a::DELETE, json!({"id":id})),
            // The host checks ownership against every retained run, not
            // only the most recent page of history.
            "automation_cancel" => (a::CANCEL, json!({"runId":args["runId"],"automationId":id})),
            _ => anyhow::bail!("Unknown automation operation"),
        };
        self.zuse.call_once(method, route(params)).await
    }

    async fn plugin_tool(&self, name: &str, args: Value) -> anyhow::Result<Value> {
        let chat_id = self
            .zuse
            .origin()
            .chat_id
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Plugins require an agent session."))?;
        let text = |key: &str| -> anyhow::Result<String> {
            args[key]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
                .ok_or_else(|| anyhow::anyhow!("Missing {key}."))
        };
        let request = match name {
            "plugins_list" => json!({"action":"list"}),
            "plugins_search" => json!({"action":"search","query":text("query")?}),
            "plugins_schema" => json!({"action":"schema","address":text("address")?}),
            "plugins_call" => {
                json!({"action":"call","address":text("address")?,"arguments":args["arguments"].as_object().ok_or_else(||anyhow::anyhow!("arguments must be an object."))?})
            }
            _ => anyhow::bail!("Unknown plugin tool."),
        };
        let params = json!({"chatId":chat_id,"request":request});
        if name == "plugins_call" {
            self.zuse
                .call_once(zuse_rpc::methods::PLUGIN_TOOLS, params)
                .await
        } else {
            self.zuse
                .call(zuse_rpc::methods::PLUGIN_TOOLS, params)
                .await
        }
    }

    /// Poll every request together, including its optional wait. A waiting
    /// first chat must not prevent subsequent chats from receiving their work.
    async fn batch(&self, args: BatchArgs, create: bool) -> anyhow::Result<Value> {
        anyhow::ensure!(
            (1..=MAX_BATCH).contains(&args.requests.len()),
            "requests must contain between 1 and {MAX_BATCH} items"
        );
        let results = futures::future::join_all(args.requests.into_iter().enumerate().map(
            |(index, args)| async move {
                let result = if create {
                    match serde_json::from_value(args) {
                        Ok(args) => self.create_chat(args).await,
                        Err(error) => Err(error.into()),
                    }
                } else {
                    match serde_json::from_value(args) {
                        Ok(args) => self.send_message(args).await,
                        Err(error) => Err(error.into()),
                    }
                };
                match result {
                    Ok(result) => json!({"index": index, "isError": false, "result": result}),
                    Err(error) => {
                        json!({"index": index, "isError": true, "error": error.to_string()})
                    }
                }
            },
        ))
        .await;
        Ok(json!({"results": results}))
    }

    async fn whoami(&self) -> anyhow::Result<Value> {
        let origin = self.zuse.origin().clone();
        let local_device = self.zuse.local_device_id().await?;
        let engine = self.zuse.engine_info().await.unwrap_or(Value::Null);
        let chat = match origin.chat_id.as_deref() {
            Some(id) => match self.zuse.resolve_chat(id).await {
                Ok(chat) => {
                    let (spaces, sessions) =
                        tokio::try_join!(self.zuse.spaces(), self.zuse.sessions())?;
                    summarize_chat(&chat, &spaces, &sessions)
                }
                Err(_) => json!({ "id": id }),
            },
            None => Value::Null,
        };
        Ok(json!({
            "chat": chat,
            "originDeviceId": origin.device_id,
            "localDeviceId": local_device,
            "workspaceScope": engine.get("workspaceScope").cloned().unwrap_or(Value::Null),
            "note": if origin.chat_id.is_some() {
                "Messages you send are attributed to this chat; it cannot message itself."
            } else {
                "Not running inside a chat: messages are sent without attribution."
            },
        }))
    }

    async fn list_devices(&self) -> anyhow::Result<Value> {
        let (devices, local) = tokio::try_join!(self.zuse.devices(), self.zuse.local_device_id())?;
        Ok(json!({
            "devices": devices.iter().map(|d| json!({
                "id": d.id,
                "name": d.name,
                "platform": d.platform,
                "local": d.id == local,
                "lastSeenAt": d.last_seen_at,
                "version": d.version,
            })).collect::<Vec<_>>()
        }))
    }

    async fn list_projects(&self, args: DeviceArgs) -> anyhow::Result<Value> {
        let (mut spaces, devices) = tokio::try_join!(self.zuse.spaces(), self.zuse.devices())?;
        if let Some(device) = args.device.as_deref() {
            let device = self.zuse.resolve_device_id(Some(device)).await?;
            spaces.retain(|s| s.device_id == device);
        }
        let device_name = |id: &str| devices.iter().find(|d| d.id == id).map(|d| d.name.clone());
        Ok(json!({
            "projects": spaces.iter().map(|s| json!({
                "id": s.id,
                "name": s.display_name(),
                "path": s.path,
                "deviceId": s.device_id,
                "deviceName": device_name(&s.device_id),
                "git": s.git_detected,
            })).collect::<Vec<_>>()
        }))
    }

    async fn list_harnesses(&self, args: DeviceArgs) -> anyhow::Result<Value> {
        let device = match args.device.as_deref() {
            Some(key) => Some(self.zuse.resolve_device_id(Some(key)).await?),
            None => None,
        };
        let harnesses = self.zuse.harnesses_on(device.as_deref()).await?;
        Ok(json!({
            "harnesses": harnesses.iter().map(|h| json!({
                "id": h.id,
                "name": h.name,
                "available": h.available(),
                "installed": h.installed,
                "steersMidTurn": h.steers_mid_turn(),
                "reasoningLevels": h.reasoning_levels,
                "claudeDefault": h.claude_default,
            })).collect::<Vec<_>>()
        }))
    }

    async fn list_models(&self, args: ListModelsArgs) -> anyhow::Result<Value> {
        let harness: HarnessId =
            parse_enum("harness", &args.harness).map_err(anyhow::Error::msg)?;
        let device = match args.device.as_deref() {
            Some(key) => Some(self.zuse.resolve_device_id(Some(key)).await?),
            None => None,
        };
        let models = self.zuse.models_on(harness, device.as_deref()).await?;
        Ok(json!({
            "harness": harness,
            "models": models.iter().map(|m| json!({
                "id": m.id,
                "label": m.label,
                "description": m.description,
                "reasoningLevels": m.reasoning_levels,
            })).collect::<Vec<_>>()
        }))
    }

    async fn list_chats(&self, args: ListChatsArgs) -> anyhow::Result<Value> {
        let (mut chats, spaces, sessions) =
            tokio::try_join!(self.zuse.chats(), self.zuse.spaces(), self.zuse.sessions())?;
        if let Some(project) = args.project.as_deref() {
            let (space, _) = self
                .zuse
                .resolve_target(Some(project), args.device.as_deref())
                .await?;
            let space = space.expect("project provided");
            chats.retain(|c| c.space_id.as_deref() == Some(space.id.as_str()));
        }
        if args.device.is_some() {
            let device = self.zuse.resolve_device_id(args.device.as_deref()).await?;
            chats.retain(|c| c.device_id == device);
        }
        if !args.include_archived {
            chats.retain(|c| !c.archived);
        }
        if let Some(parent) = args.parent.as_deref() {
            let parent = self.zuse.resolve_chat(parent).await?;
            chats.retain(|c| c.parent_chat_id.as_deref() == Some(parent.id.as_str()));
        }
        chats.sort_by(|a, b| {
            let a_at = a.last_message_at.unwrap_or(a.created_at);
            let b_at = b.last_message_at.unwrap_or(b.created_at);
            b_at.cmp(&a_at)
        });
        let total = chats.len();
        let limit = args.limit.unwrap_or(50).clamp(1, 500);
        Ok(json!({
            "total": total,
            "chats": chats.iter().take(limit)
                .map(|c| summarize_chat(c, &spaces, &sessions))
                .collect::<Vec<_>>()
        }))
    }

    async fn get_chat(&self, args: ChatArgs) -> anyhow::Result<Value> {
        let chat = self.zuse.resolve_chat(&args.chat).await?;
        let (spaces, sessions, entries) = tokio::try_join!(
            self.zuse.spaces(),
            self.zuse.sessions(),
            self.zuse.transcript_on(&chat.id, Some(&chat.device_id))
        )?;
        let rendered = render_entries(&entries, RenderOptions::default());
        let mut summary = summarize_chat(&chat, &spaces, &sessions);
        summary["messageCount"] = json!(rendered.len());
        summary["pendingInput"] = last_pending_input(&rendered).unwrap_or(Value::Null);
        summary["lastMessage"] = rendered.last().map(|m| json!(m)).unwrap_or(Value::Null);
        Ok(summary)
    }

    async fn create_chat(&self, args: CreateChatArgs) -> anyhow::Result<Value> {
        if let Some(origin) = self.zuse.origin().chat_id.as_deref() {
            let chat = self.zuse.resolve_chat(origin).await?;
            anyhow::ensure!(
                chat.parent_chat_id.is_none(),
                "Side chats cannot create chats. Ask your parent chat to create another side chat."
            );
        }
        // Parent: the explicit `parent` argument, else the chat this server
        // speaks for. Resolved so a prefix/title works and a typo fails loud.
        let explicit_parent = args
            .parent
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty());
        anyhow::ensure!(
            args.kind != Some(ChatKind::Chat) || explicit_parent.is_none(),
            "kind chat cannot have a parent"
        );
        let parent_chat_id = if args.kind == Some(ChatKind::Chat) {
            None
        } else {
            match explicit_parent {
                Some(key) => Some(self.zuse.resolve_chat(key).await?.id),
                None => self.zuse.origin().chat_id.clone(),
            }
            // A hidden voice orchestrator creates top-level sessions.
            .filter(|parent| !zuse_protocol::voice::is_orchestrator_chat(parent))
        };
        anyhow::ensure!(
            args.kind != Some(ChatKind::Side) || parent_chat_id.is_some(),
            "kind side requires a parent or origin chat"
        );
        let kind = if parent_chat_id.is_some() {
            ChatKind::Side
        } else {
            ChatKind::Chat
        };

        if let Some(parent) = parent_chat_id.as_deref() {
            let chat = self.zuse.resolve_chat(parent).await?;
            anyhow::ensure!(
                chat.parent_chat_id.is_none(),
                "Cannot create a child of a side chat. Choose a top-level parent chat."
            );
        }
        let (space, device_id) = self
            .zuse
            .resolve_target(args.project.as_deref(), args.device.as_deref())
            .await?;
        let harnesses = self.zuse.harnesses_on(Some(&device_id)).await?;
        let harness = match args.harness.as_deref() {
            Some(raw) => {
                let id: HarnessId = parse_enum("harness", raw).map_err(anyhow::Error::msg)?;
                anyhow::ensure!(
                    harnesses.iter().any(|h| h.id == id && h.available()),
                    "harness {raw} is not available on device {device_id} (see list_harnesses with device)"
                );
                id
            }
            None => default_harness(&harnesses).with_context(|| format!("device {device_id}"))?,
        };
        if let Some(model) = args.model.as_deref() {
            let models = self.zuse.models_on(harness, Some(&device_id)).await?;
            anyhow::ensure!(
                models.iter().any(|m| m.id == model),
                "model {model:?} is not offered by {harness:?} on device {device_id}; available: {}",
                models
                    .iter()
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        let reasoning: Option<ReasoningLevel> = match args.reasoning.as_deref() {
            Some(raw) => Some(parse_enum("reasoning level", raw).map_err(anyhow::Error::msg)?),
            None => None,
        };
        let sandbox: SandboxLevel = match args.sandbox.as_deref() {
            Some(raw) => parse_enum("sandbox", raw).map_err(anyhow::Error::msg)?,
            None => SandboxLevel::WorkspaceWrite,
        };
        let config = ChatConfig {
            plan: args.plan,
            harness,
            model: args.model.clone(),
            reasoning,
            model_options: Default::default(),
            sandbox,
        };

        let chat_id = uuid::Uuid::new_v4().to_string();
        let mut mutate = json!({
            "op": "createChat",
            "chatId": chat_id,
            "deviceId": device_id,
            "config": config,
        });
        if let Some(space) = &space {
            mutate["spaceId"] = json!(space.id);
        }
        if let Some(parent) = &parent_chat_id {
            mutate["parentChatId"] = json!(parent);
        }
        if let Some(branch) = args
            .branch
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
        {
            mutate["branch"] = json!(branch);
        }
        let mut cwd = args
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_owned);
        // A projectless chat runs in its own scratch folder on a host that
        // creates them; naming it here keeps createChat and the first run
        // in agreement.
        if space.is_none()
            && cwd.is_none()
            && self.zuse.devices().await?.iter().any(|d| {
                d.id == device_id
                    && d.capabilities
                        .iter()
                        .any(|c| c == zuse_protocol::capabilities::PROJECTLESS_SCRATCH_V1)
            })
        {
            cwd = Some(zuse_protocol::projectless::scratch_cwd(
                &chat_id,
                chrono::Utc::now(),
            ));
        }
        if let Some(cwd) = &cwd {
            mutate["cwd"] = json!(cwd);
        }
        self.zuse.mutate(mutate).await?;
        if let Some(title) = args
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            self.zuse
                .mutate(json!({ "op": "renameChat", "chatId": chat_id, "title": title }))
                .await?;
        }

        let mut result = json!({
            "chatId": chat_id,
            "kind": kind,
            "deviceId": device_id,
            "project": space.as_ref().map(|s| json!({ "id": s.id, "name": s.display_name(), "path": s.path })),
            "harness": harness,
            "model": args.model,
            "reasoning": reasoning,
            "title": args.title,
            "parentChatId": parent_chat_id,
        });
        if let Some(prompt) = args.prompt.filter(|p| !p.trim().is_empty()) {
            // The row may not have folded into WatchChats yet; build the
            // chat locally from what we just wrote rather than re-reading.
            let chat = Chat {
                id: chat_id.clone(),
                device_id: device_id.clone(),
                title: args.title.clone(),
                archived: false,
                cwd: cwd.clone(),
                branch: args.branch.clone(),
                checkout_id: None,
                source_context: None,
                config: Some(config),
                last_message_preview: None,
                last_message_at: None,
                created_at: chrono::Utc::now(),
                harness_session_id: None,
                harness_session_cwd: None,
                parent_chat_id: parent_chat_id.clone(),
                thread_id: None,
                space_id: space.as_ref().map(|s| s.id.clone()),
                last_seen_at: None,
                room_gen: None,
            };
            let sent = self
                .deliver(&chat, space.as_ref(), &harnesses, None, prompt, "run")
                .await?;
            result["sent"] = sent;
            let pending = Arc::new(PendingTurn {
                baseline: None,
                // A new chat has no earlier messages.
                start: TurnStart::default(),
            });
            self.pending_turns
                .lock()
                .await
                .insert(chat.id.clone(), pending.clone());
            if args.wait {
                result["turn"] = self
                    .await_pending_turn(&chat, pending, wait_duration(args.timeout_secs))
                    .await?;
            }
        }
        Ok(result)
    }

    async fn read_chat(&self, args: ReadChatArgs) -> anyhow::Result<Value> {
        let chat = self.zuse.resolve_chat(&args.chat).await?;
        let entries = self
            .zuse
            .transcript_on(&chat.id, Some(&chat.device_id))
            .await?;
        if let Some(message_id) = &args.message_id {
            let entry = entries
                .iter()
                .find(|entry| &entry.id == message_id)
                .context("message_id not found in this chat; browse read_chat for saved ids")?;
            let limit = args.content_limit.unwrap_or(8000).clamp(4, 8000);
            if let Some(part_id) = &args.tool_part_id {
                let (output, reference) = entry
                    .parts
                    .iter()
                    .find_map(|part| match part {
                        zuse_doc::MessagePart::Tool {
                            id,
                            output,
                            output_ref,
                            ..
                        } if id == part_id => Some((output.as_deref(), output_ref.as_deref())),
                        _ => None,
                    })
                    .context("tool_part_id not found in this message")?;
                if let Some(reference) = reference {
                    // Only accept a reference read from this resolved chat's
                    // saved tool part, never a caller-supplied blob path.
                    let page = self
                        .zuse
                        .call(
                            zuse_rpc::methods::FETCH_TOOL_BLOB,
                            json!({
                                "blobRef": reference, "targetDeviceId": chat.device_id,
                                "offset": args.content_offset, "limit": limit
                            }),
                        )
                        .await?;
                    let reply = json!({"messageId":message_id,"toolPartId":part_id,
                        "content":page["text"],"offset":args.content_offset,
                        "nextOffset":page["nextOffset"],"totalBytes":page["totalBytes"],"done":page["done"]});
                    return bounded_content_reply(reply);
                }
                return content_page(output.unwrap_or_default(), args.content_offset, limit);
            }
            return visible_message_page(entry, args.content_offset, limit);
        }
        anyhow::ensure!(
            args.tool_part_id.is_none(),
            "tool_part_id requires message_id"
        );
        if args.message_ids_only {
            let end = entries.len().saturating_sub(args.offset);
            let start = end.saturating_sub(args.limit.unwrap_or(40).clamp(1, 500));
            let ids: Vec<_> = entries[start..end].iter().map(|entry| &entry.id).collect();
            return bounded_content_reply(json!({"messageIds":ids,
                "olderRemaining":start,"newerSkipped":entries.len()-end,"total":entries.len()}));
        }
        let rendered = render_entries(
            &entries,
            RenderOptions {
                include_reasoning: args.include_reasoning,
                include_tools: args.include_tools.unwrap_or(true),
            },
        );
        let total = rendered.len();
        let limit = args.limit.unwrap_or(40).clamp(1, 500);
        let end = total.saturating_sub(args.offset);
        let start = end.saturating_sub(limit);
        let window = &rendered[start..end];
        Ok(json!({
            "chatId": chat.id,
            "title": chat.title,
            "total": total,
            "returned": window.len(),
            "olderRemaining": start,
            "newerSkipped": total - end,
            "pendingInput": last_pending_input(&rendered),
            "messages": window,
        }))
    }

    async fn send_message(&self, args: SendArgs) -> anyhow::Result<Value> {
        let text = args.text.trim();
        if text.is_empty() {
            anyhow::bail!("text is empty");
        }
        let chat = self.zuse.resolve_chat(&args.chat).await?;
        if self.zuse.origin().chat_id.as_deref() == Some(chat.id.as_str()) {
            anyhow::bail!(
                "refusing to send a message to your own chat ({})",
                short(&chat.id)
            );
        }
        let (spaces, sessions, harnesses) = tokio::try_join!(
            self.zuse.spaces(),
            self.zuse.sessions(),
            self.zuse.harnesses_on(Some(&chat.device_id))
        )?;
        let space = chat
            .space_id
            .as_deref()
            .and_then(|id| spaces.iter().find(|s| s.id == id));
        let baseline = session_for(&sessions, &chat);
        let mode = args.mode.as_deref().unwrap_or("auto");
        let message_ids = self
            .zuse
            .transcript_on(&chat.id, Some(&chat.device_id))
            .await?
            .into_iter()
            .map(|m| m.id)
            .collect();
        let body = self.attribute(&chat, text).await;
        let mut result = json!({
            "chatId": chat.id,
            "title": chat.title,
        });
        result["sent"] = self
            .deliver(&chat, space, &harnesses, baseline.as_ref(), body, mode)
            .await?;
        let pending = Arc::new(PendingTurn {
            baseline,
            start: TurnStart { message_ids },
        });
        self.pending_turns
            .lock()
            .await
            .insert(chat.id.clone(), pending.clone());
        if args.wait {
            result["turn"] = self
                .await_pending_turn(&chat, pending, wait_duration(args.timeout_secs))
                .await?;
        }
        Ok(result)
    }

    async fn wait_for_turn(&self, args: WaitArgs) -> anyhow::Result<Value> {
        let chat = self.zuse.resolve_chat(&args.chat).await?;
        let pending = self.pending_turns.lock().await.get(&chat.id).cloned();
        let turn = match pending {
            Some(pending) => {
                self.await_pending_turn(&chat, pending, wait_duration(args.timeout_secs))
                    .await?
            }
            None => {
                self.await_turn(
                    &chat,
                    None,
                    false,
                    wait_duration(args.timeout_secs),
                    TurnStart::default(),
                )
                .await?
            }
        };
        Ok(json!({ "chatId": chat.id, "title": chat.title, "turn": turn }))
    }

    async fn archive_chat(&self, args: ArchiveArgs) -> anyhow::Result<Value> {
        let chat = self.zuse.resolve_chat(&args.chat).await?;
        let archived = args.archived.unwrap_or(true);
        self.zuse
            .mutate(json!({ "op": "setChatArchived", "chatId": chat.id, "archived": archived }))
            .await?;
        Ok(json!({ "chatId": chat.id, "title": chat.title, "archived": archived }))
    }

    async fn show_visual(&self, args: ShowVisualArgs) -> anyhow::Result<Value> {
        let chat_id = self
            .zuse
            .origin()
            .chat_id
            .clone()
            .context("show_visual only works from an agent Zuse launched in a chat")?;
        let assets = read_visual_assets(&args.assets).await?;
        let shown = self
            .zuse
            .call(
                zuse_rpc::methods::PUBLISH_VISUAL,
                json!({
                    "chatId": chat_id,
                    "title": args.title,
                    "script": args.script,
                    "assets": assets,
                }),
            )
            .await?;
        Ok(json!({
            "visual": shown,
            "message": "Shown to the reader above your reply. Don't mention or describe the visual; reply with only what it doesn't already say.",
        }))
    }

    async fn show_ui(&self, args: ShowUiArgs) -> anyhow::Result<Value> {
        let chat_id = self
            .zuse
            .origin()
            .chat_id
            .clone()
            .context("show_ui only works from an agent Zuse launched in a chat")?;
        // Checked here first so the agent gets every problem with line
        // numbers without a round trip; the engine checks again.
        zuse_ui_block::validate(&args.spec).map_err(|e| anyhow::anyhow!("{e}"))?;
        let shown = self
            .zuse
            .call(
                zuse_rpc::methods::PUBLISH_UI_BLOCK,
                json!({ "chatId": chat_id, "spec": args.spec }),
            )
            .await?;
        Ok(json!({
            "ok": true,
            "id": shown["id"],
            "message": "Shown below your reply. Don't restate it; reply with only what it doesn't already say.",
        }))
    }

    async fn plugins_connect(&self, args: PluginsConnectArgs) -> anyhow::Result<Value> {
        let chat_id = self
            .zuse
            .origin()
            .chat_id
            .clone()
            .context("plugins_connect only works from an agent Zuse launched in a chat")?;
        let spec = connect_spec(&args)?;
        zuse_ui_block::validate(&spec).map_err(|e| anyhow::anyhow!("{e}"))?;
        let shown = self
            .zuse
            .call(
                zuse_rpc::methods::PUBLISH_UI_BLOCK,
                json!({ "chatId": chat_id, "spec": spec }),
            )
            .await?;
        Ok(json!({
            "ok": true,
            "id": shown["id"],
            "message": "The connection card is shown below your reply and updates live. Don't describe it; the user finishes signing in there.",
        }))
    }

    /// A setup chat's image tools (see [`crate::machine_setup`]).
    async fn machine_setup_tool(&self, name: &str, args: Value) -> anyhow::Result<Value> {
        use crate::machine_setup as setup;
        use zuse_protocol::machine_setup::Request;
        if name == setup::TEST {
            let script = args["setup_script"]
                .as_str()
                .context("Specify setup_script")?;
            return setup::test_script(script, args["timeout_seconds"].as_u64()).await;
        }
        let chat_id = self
            .zuse
            .origin()
            .chat_id
            .clone()
            .context("Image tools only work from an agent Zuse launched in a chat")?;
        let request = if name == setup::GET {
            Request::Get
        } else {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Propose {
                setup_script: String,
                repositories: Vec<String>,
                #[serde(default)]
                notes: Option<String>,
            }
            let p: Propose = serde_json::from_value(args).map_err(|e| anyhow::anyhow!("{e}"))?;
            Request::Propose {
                setup_script: p.setup_script,
                repositories: p.repositories,
                notes: p.notes,
            }
        };
        let proposing = matches!(request, Request::Propose { .. });
        let result = self
            .zuse
            .call_once(
                zuse_protocol::machine_setup::METHOD,
                json!({"chatId":chat_id,"request":request}),
            )
            .await
            .map_err(setup::explain)?;
        if !proposing {
            return Ok(result);
        }
        let id = result["proposalId"]
            .as_str()
            .context("proposal without an id")?;
        let spec = setup::proposal_spec(id);
        zuse_ui_block::validate(&spec).map_err(|e| anyhow::anyhow!("{e}"))?;
        self.zuse
            .call(
                zuse_rpc::methods::PUBLISH_UI_BLOCK,
                json!({ "chatId": chat_id, "spec": spec }),
            )
            .await?;
        Ok(json!({
            "ok": true,
            "proposalId": id,
            "message": "The draft is updated; the user sees it above their composer with Rebuild and rebuilds when they are done. Tell them in one line what changed and keep going; when they say they are finished, ask them to press Rebuild.",
        }))
    }

    async fn interrupt_chat(&self, args: ChatArgs) -> anyhow::Result<Value> {
        let chat = self.zuse.resolve_chat(&args.chat).await?;
        let command_id = self
            .zuse
            .queue_command(&chat.id, &SessionCommandPayload::Interrupt {})
            .await?;
        Ok(json!({ "chatId": chat.id, "commandId": command_id }))
    }

    async fn respond_to_input(&self, args: RespondArgs) -> anyhow::Result<Value> {
        let chat = self.zuse.resolve_chat(&args.chat).await?;
        let request_id = match args.request_id {
            Some(id) => id,
            None => {
                let entries = self
                    .zuse
                    .transcript_on(&chat.id, Some(&chat.device_id))
                    .await?;
                let rendered = render_entries(&entries, RenderOptions::default());
                last_pending_input(&rendered)
                    .and_then(|p| {
                        p.get("requestId")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                    .ok_or_else(|| {
                        anyhow::anyhow!("chat {} has no pending question", short(&chat.id))
                    })?
            }
        };
        if args.answers.is_empty() {
            anyhow::bail!("answers is empty");
        }
        let answers = args
            .answers
            .into_iter()
            .map(|a| UserInputAnswer {
                question_id: a.question_id,
                labels: a.labels,
            })
            .collect();
        let command_id = self
            .zuse
            .queue_command(
                &chat.id,
                &SessionCommandPayload::RespondInput {
                    request_id: request_id.clone(),
                    answers,
                },
            )
            .await?;
        Ok(json!({ "chatId": chat.id, "requestId": request_id, "commandId": command_id }))
    }

    // ---- shared pieces -------------------------------------------------------

    /// Prefix the sender's identity when this server speaks for a chat, so
    /// the receiving agent (and the human reading that transcript) can tell
    /// an agent-to-agent message from a typed one. Reply instructions always
    /// use the full id: display prefixes need not uniquely identify a chat.
    async fn attribute(&self, target: &Chat, text: &str) -> String {
        let Some(origin_id) = self.zuse.origin().chat_id.as_deref() else {
            return text.to_owned();
        };
        if origin_id == target.id {
            return text.to_owned();
        }
        let title = match self.zuse.resolve_chat(origin_id).await {
            Ok(chat) => chat.title,
            Err(_) => None,
        };
        let label = match title {
            Some(title) if !title.trim().is_empty() => {
                format!("{} ({})", title.trim(), short(origin_id))
            }
            _ => short(origin_id).to_owned(),
        };
        format!(
            "[Message from Zuse chat {label}. Reply to it with the Zuse `send_message` tool, chat {}.]\n\n{text}",
            origin_id
        )
    }

    /// Pick and perform the delivery the composer would.
    async fn deliver(
        &self,
        chat: &Chat,
        space: Option<&Space>,
        harnesses: &[HarnessInfo],
        session: Option<&Session>,
        text: String,
        mode: &str,
    ) -> anyhow::Result<Value> {
        let harness = chat
            .config
            .as_ref()
            .map(|c| c.harness)
            .map_or_else(|| default_harness(harnesses), Ok)?;
        let (status, _) = status_of(session);
        // A quiet tool call can outlive the UI's stale-status window. Route
        // through steering and let the host decide whether a live run exists.
        let live = session.map(|s| s.status).unwrap_or(SessionStatus::Idle);
        let chosen = match mode {
            "auto" => match live {
                SessionStatus::Idle | SessionStatus::Errored => "run",
                SessionStatus::Working => "steer",
                SessionStatus::AwaitingInput => anyhow::bail!(
                    "chat {} is waiting for an answer; use respond_to_input (or mode 'queue' to hold this message for after the turn)",
                    short(&chat.id)
                ),
            },
            "run" | "steer" | "queue" => mode,
            other => anyhow::bail!("unknown mode {other:?}; expected auto, run, steer, or queue"),
        };
        let id = match chosen {
            "run" => {
                let config = chat.config.clone();
                let cwd = chat
                    .cwd
                    .clone()
                    .or_else(|| space.map(|s| s.path.clone()))
                    .unwrap_or_else(|| "~".into());
                let request = RunRequest {
                    plan: config.as_ref().is_some_and(|c| c.plan),
                    mcp: None,
                    prompt: text,
                    harness: Some(harness),
                    model: config.as_ref().and_then(|c| c.model.clone()),
                    reasoning: config.as_ref().and_then(|c| c.reasoning),
                    model_options: config
                        .as_ref()
                        .map(|c| c.model_options.clone())
                        .unwrap_or_default(),
                    cwd,
                    sandbox: config
                        .as_ref()
                        .map(|c| c.sandbox)
                        .unwrap_or(SandboxLevel::WorkspaceWrite),
                    auto_approve: false,
                    resume: None,
                    attachments: Vec::new(),
                    worktree: None,
                };
                self.zuse
                    .queue_command(
                        &chat.id,
                        &SessionCommandPayload::Run {
                            request,
                            message_id: uuid::Uuid::new_v4().to_string(),
                        },
                    )
                    .await?
            }
            "steer" => {
                self.zuse
                    .queue_command(
                        &chat.id,
                        &SessionCommandPayload::Steer {
                            prompt: text,
                            message_id: Some(uuid::Uuid::new_v4().to_string()),
                        },
                    )
                    .await?
            }
            _ => self.zuse.queue_message(&chat.id, &text).await?,
        };
        Ok(json!({
            "delivery": chosen,
            "id": id,
            "chatStatusAtSend": status,
        }))
    }

    async fn await_pending_turn(
        &self,
        chat: &Chat,
        pending: Arc<PendingTurn>,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        let turn = self
            .await_turn(
                chat,
                pending.baseline.as_ref(),
                true,
                timeout,
                pending.start.clone(),
            )
            .await?;
        if turn["timedOut"] == false {
            let mut turns = self.pending_turns.lock().await;
            // A concurrent send may already have installed a newer baseline.
            if turns
                .get(&chat.id)
                .is_some_and(|p| Arc::ptr_eq(p, &pending))
            {
                turns.remove(&chat.id);
            }
        }
        Ok(turn)
    }

    /// Wait, then report the outcome with the assistant messages that
    /// are not in `start`'s baseline.
    async fn await_turn(
        &self,
        chat: &Chat,
        baseline: Option<&Session>,
        expect_turn: bool,
        timeout: Duration,
        start: TurnStart,
    ) -> anyhow::Result<Value> {
        let deadline = Instant::now() + timeout;
        let (mut outcome, session) = self
            .zuse
            .wait_for_turn(chat, baseline, expect_turn, timeout)
            .await?;
        // Registry session updates can arrive before the separate transcript doc.
        // Keep the same deadline while waiting for a response to this send.
        let mut rendered = Vec::new();
        let mut replies = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                if outcome == TurnOutcome::Completed && expect_turn {
                    outcome = TurnOutcome::TimedOut;
                }
                break;
            }
            let entries = match tokio::time::timeout(
                remaining,
                self.zuse.transcript_on(&chat.id, Some(&chat.device_id)),
            )
            .await
            {
                Ok(entries) => entries?,
                Err(_) => {
                    outcome = TurnOutcome::TimedOut;
                    break;
                }
            };
            rendered = render_entries(&entries, RenderOptions::default());
            replies = rendered
                .iter()
                .filter(|m| m.role == zuse_doc::MessageRole::Assistant)
                .filter(|m| !start.message_ids.contains(&m.id))
                .cloned()
                .collect();
            if !expect_turn
                || outcome != TurnOutcome::Completed
                || replies
                    .iter()
                    .any(|m| m.status != Some(zuse_doc::MessageStatus::Streaming))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100).min(remaining)).await;
        }
        let (status, _) = status_of(session.as_ref());
        Ok(json!({
            "outcome": outcome,
            "status": status,
            "timedOut": outcome == TurnOutcome::TimedOut,
            "pendingInput": last_pending_input(&rendered),
            "replies": replies,
        }))
    }
}

/// The Claude entry the device marks as its Claude default, else claude-code
/// when it is offered here, else the first available harness.
fn default_harness(harnesses: &[HarnessInfo]) -> anyhow::Result<HarnessId> {
    harnesses
        .iter()
        .find(|h| h.claude_default && h.available())
        .or_else(|| {
            harnesses
                .iter()
                .find(|h| h.id == HarnessId::ClaudeCode && h.available())
        })
        .or_else(|| {
            harnesses
                .iter()
                .find(|h| h.available() && h.id != HarnessId::Mock)
        })
        .map(|h| h.id)
        .ok_or_else(|| {
            anyhow::anyhow!("no harness is available on this device (see list_harnesses)")
        })
}

#[cfg(test)]
mod tests {
    /// The engine parses these with the shared protocol type.
    #[test]
    fn computer_tool_calls_become_protocol_requests_with_bounded_deadlines() {
        use serde_json::json;
        use zuse_protocol::computer_tasks::Request;
        let id = uuid::Uuid::new_v4();
        let run = super::computer_request(
            "run_on_computer",
            &json!({"device_id":"mac","command":"cargo test","timeout_seconds":1800}),
            id,
        )
        .unwrap();
        match serde_json::from_value::<Request>(run).unwrap() {
            Request::Command {
                device_id,
                command,
                cwd,
                request_id,
                timeout_seconds,
            } => {
                assert_eq!(
                    (
                        device_id.as_deref(),
                        command.as_str(),
                        cwd,
                        request_id,
                        timeout_seconds
                    ),
                    (Some("mac"), "cargo test", None, id, Some(1800))
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        // Without a device the request goes to the chat's primary computer.
        let default =
            super::computer_request("run_on_computer", &json!({"command":"ls","cwd":"/tmp"}), id)
                .unwrap();
        assert!(matches!(
            serde_json::from_value::<Request>(default).unwrap(),
            Request::Command {
                device_id: None,
                timeout_seconds: None,
                cwd: Some(_),
                ..
            }
        ));
        for bad in [json!(0), json!(3601), json!("600"), json!(-5)] {
            assert!(
                super::computer_request(
                    "run_on_computer",
                    &json!({"device_id":"mac","command":"ls","timeout_seconds":bad}),
                    id
                )
                .is_err()
            );
        }
        assert!(
            super::computer_request(
                "run_on_computer",
                &json!({"device_id":"mac","command":"  "}),
                id
            )
            .is_err()
        );
        let computers = super::computer_request("list_attached_computers", &json!({}), id).unwrap();
        assert!(matches!(
            serde_json::from_value::<Request>(computers).unwrap(),
            Request::Computers
        ));
    }

    /// "Run it on my build box" needs no list call first.
    #[test]
    fn a_named_computer_resolves_to_its_device() {
        use serde_json::json;
        let computers = json!([
            {"deviceId":"mac","name":"Swaraj's MacBook","online":true},
            {"deviceId":"box","name":"Build box","online":false},
            {"deviceId":"a","name":"Twin","online":true},{"deviceId":"b","name":"twin","online":true}]);
        assert_eq!(
            super::computer_named(&computers, " build BOX ").unwrap(),
            "box"
        );
        assert_eq!(
            super::computer_named(&computers, "Swaraj's MacBook").unwrap(),
            "mac"
        );
        let missing = super::computer_named(&computers, "Laptop")
            .unwrap_err()
            .to_string();
        assert!(missing.contains("no computer named \"Laptop\"") && missing.contains("Build box"));
        let twins = super::computer_named(&computers, "TWIN")
            .unwrap_err()
            .to_string();
        assert!(twins.contains("device_id"), "{twins}");
        let none = super::computer_named(&json!([]), "Mac")
            .unwrap_err()
            .to_string();
        assert!(
            none.contains("Use this computer from cloud chats"),
            "{none}"
        );
    }

    /// Only cloud chats load the computer tools up front.
    #[test]
    fn cloud_chats_list_the_computer_tools_up_front() {
        let tools = |cloud| {
            let zuse = crate::Zuse::new(
                "ws://127.0.0.1:1".into(),
                crate::Origin {
                    chat_id: Some("chat".into()),
                    device_id: Some("local".into()),
                },
            );
            super::Tools::new(std::sync::Arc::new(zuse))
                .with_cloud_computers(cloud)
                .listing()
        };
        let up_front = |listing: &[serde_json::Value]| {
            let mut names: Vec<String> = listing
                .iter()
                .filter(|t| t["_meta"]["anthropic/alwaysLoad"] == true)
                .map(|t| t["name"].as_str().unwrap().to_owned())
                .collect();
            names.sort();
            names
        };
        let cloud = tools(true);
        assert_eq!(
            up_front(&cloud),
            ["list_attached_computers", "run_on_computer"]
        );
        let run = cloud
            .iter()
            .find(|t| t["name"] == "run_on_computer")
            .unwrap();
        assert!(run["inputSchema"]["properties"]["computer"].is_object());
        assert!(up_front(&tools(false)).is_empty());
    }

    #[test]
    fn workers_get_issue_reporting_without_coordinator_management_tools() {
        let zuse = crate::Zuse::new(
            "ws://127.0.0.1:1".into(),
            crate::Origin {
                chat_id: Some("worker".into()),
                device_id: Some("local".into()),
            },
        )
        .with_control_context(None, false)
        .with_worker_context(true);
        let tools = super::Tools::new(std::sync::Arc::new(zuse)).list();
        assert!(tools.iter().any(|t| t.name == "zapper_command"));
        assert!(!tools.iter().any(|t| matches!(
            t.name,
            "zapper_events" | "zapper_files" | "zapper_acknowledge"
        )));
        assert!(tools.iter().any(|t| t.name == "list_projects"));
        assert_eq!(super::renamed("zot_command"), "zapper_command"); // legacy name, remove after one release
        assert_eq!(super::renamed("zapper_command"), "zapper_command");
        assert_eq!(super::renamed("list_projects"), "list_projects");
    }

    #[test]
    fn zapper_command_tool_cannot_drift_from_the_command_schema() {
        let description = super::zapper_command_description();
        let schema = super::zapper_command_schema();
        let defs = zuse_protocol::zappers::command_schema()["$defs"].clone();
        let action = &defs["ZapperAction"];
        // Every variant the engine accepts, with each required field.
        for variant in action["oneOf"].as_array().unwrap() {
            let kind = variant["properties"]["type"]["const"].as_str().unwrap();
            let shape = zuse_protocol::zappers::action_shapes()
                .into_iter()
                .find(|s| s.kind == kind)
                .unwrap();
            assert!(description.contains(&shape.signature()), "{kind}");
            for field in variant["required"].as_array().unwrap() {
                let field = field.as_str().unwrap();
                assert!(field == "type" || shape.fields.contains(&(field.into(), true)));
            }
        }
        // The nested shapes the prose spells out name every field.
        for (name, value) in [
            ("details", &defs["ZapperIssueDetails"]),
            ("worker", &defs["ZapperWorker"]),
            ("decision", &defs["ZapperDecision"]),
        ] {
            for field in value["properties"].as_object().unwrap().keys() {
                assert!(
                    description.contains(field.as_str()),
                    "{name}.{field} is missing from the zapper_command description"
                );
            }
        }
        assert!(description.contains("restoreFile {path, version, expectedVersion}"));
        assert!(description.contains("INSTRUCTIONS.md"));
        assert!(description.contains("fullState"));
        assert!(schema["properties"]["fullState"].is_object());
        assert!(schema["properties"]["action"]["anyOf"].is_array());
    }

    #[test]
    fn zapper_reads_ask_for_compact_lists_and_pending_events_by_default() {
        let (request, list) = super::issue_request(json!({"zapperId": "z"}));
        assert_eq!(request, json!({"zapperId": "z", "list": true}));
        assert_eq!(list, Some(false));
        let (request, list) = super::issue_request(json!({"zapperId": "z", "closed": true}));
        assert_eq!(
            request,
            json!({"zapperId": "z", "closed": true, "list": true})
        );
        assert_eq!(list, Some(true));
        // The whole board and single issues read as before.
        let (request, list) =
            super::issue_request(json!({"zapperId": "z", "full": true, "closed": true}));
        assert_eq!(request, json!({"zapperId": "z"}));
        assert_eq!(list, None);
        let (request, list) = super::issue_request(json!({"zapperId": "z", "issueId": "ZAP-3"}));
        assert_eq!(request, json!({"zapperId": "z", "issueId": "ZAP-3"}));
        assert_eq!(list, None);
        // An engine from before the list answers with the whole board.
        let old = json!({"revision": 2, "config": {}, "workers": [], "decisions": [], "issues": [
            {"id": "a", "code": "ZAP-1", "title": "Old", "status": "done"},
            {"id": "b", "code": "ZAP-2", "details": {"title": "Live", "status": "todo", "description": "d".repeat(4000)},
             "threads": [], "pullRequests": [], "updatedAt": 1, "recentActivity": [{"text": "t".repeat(600)}]},
        ]});
        let listed = super::issue_reply(old.clone(), Some(false));
        assert_eq!(listed["issues"].as_array().unwrap().len(), 1);
        assert!(listed.to_string().len() < old.to_string().len() / 5);
        assert_eq!(super::issue_reply(old.clone(), None), old);
        let compact = json!({"revision": 2, "issues": []});
        assert_eq!(super::issue_reply(compact.clone(), Some(false)), compact);

        let (request, history) = super::events_request(json!({"zapperId": "z"}));
        assert_eq!(request, json!({"zapperId": "z", "pending": true}));
        assert!(!history);
        let (request, history) = super::events_request(json!({"zapperId": "z", "history": true}));
        assert_eq!(request, json!({"zapperId": "z", "pending": false}));
        assert!(history);
        let tools = super::Tools::new(std::sync::Arc::new(
            crate::Zuse::new(
                "ws://127.0.0.1:1".into(),
                crate::Origin {
                    chat_id: Some("c".into()),
                    device_id: None,
                },
            )
            .with_control_context(None, true),
        ))
        .list();
        let schema = |name: &str| {
            tools
                .iter()
                .find(|t| t.name == name)
                .map(|t| t.input_schema.clone())
        };
        let issue = schema("zapper_issue").unwrap();
        assert!(issue["properties"]["closed"].is_object());
        assert!(issue["properties"]["full"].is_object());
        assert!(schema("zapper_events").unwrap()["properties"]["history"].is_object());
    }

    #[test]
    fn zapper_command_results_are_compact_unless_full_state_is_asked() {
        use zuse_protocol::zappers::*;
        let zapper = Zapper {
            id: "z".into(),
            revision: 12,
            activity_revision: 0,
            config: ZapperConfig {
                name: "n".into(),
                purpose: "p".repeat(20_000),
                home_device_id: "d".into(),
                repositories: vec![],
                coordinator_model: ZapperModel {
                    harness: "mock".into(),
                    model: None,
                    model_options: Default::default(),
                },
                worker_device_id: "d".into(),
                max_concurrent_workers: 1,
                max_followups: 1,
                avatar: None,
                avatar_image: None,
            },
            status: ZapperStatus::Active,
            coordinator_chat_id: "zapper-z-0".into(),
            previous_coordinator_chats: vec![],
            workers: vec![],
            decisions: vec![],
            issues: vec![ZapperIssue {
                id: "fix".into(),
                number: 4,
                details: ZapperIssueDetails {
                    title: "Fix".into(),
                    description: "d".repeat(20_000),
                    ..Default::default()
                },
                created_at: 0,
                updated_at: 0,
                threads: vec![],
                pull_requests: vec![],
                activity: vec![],
            }],
            folders: vec![],
        };
        let full = serde_json::to_value(Some(&zapper)).unwrap();
        let args = json!({
            "commandId": "c", "zapperId": "z", "expectedRevision": 11,
            "action": {"type": "commentIssue", "issueId": "fix", "text": "hi"}
        });
        let compact = super::compact_command_result(&args, full.clone());
        assert_eq!(compact["revision"], 12);
        assert_eq!(compact["issue"]["code"], "ZAP-4");
        assert!(compact.to_string().len() < full.to_string().len() / 20);
        // Unrecognised replies pass through untouched.
        assert_eq!(
            super::compact_command_result(&args, json!({"other": 1})),
            json!({"other": 1})
        );
    }

    use super::*;
    use crate::zuse::Origin;
    use async_trait::async_trait;
    use futures::StreamExt;
    use std::sync::Mutex;
    use zuse_rpc::{RpcError, RpcReply, RpcService, memory_client, methods};

    /// Two devices with distinct catalogs and repeated project paths, plus
    /// two chats with a two-message transcript. Writes are recorded for assertions.
    #[derive(Default)]
    struct World {
        writes: Mutex<Vec<(String, Value)>>,
        proxy_default: bool,
        dispatch_barrier: Option<tokio::sync::Barrier>,
        beta_parent: Option<String>,
        beta_remote: bool,
        extra_chats: Vec<Value>,
        catalog_error: Option<&'static str>,
        reads: Mutex<Vec<(String, Value)>>,
        content_entries: Option<Value>,
        tool_blob: Option<String>,
    }

    fn stream(item: Value) -> RpcReply {
        RpcReply::Stream(futures::stream::iter(vec![item]).boxed())
    }

    #[async_trait]
    impl RpcService for World {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            if matches!(method, methods::LIST_HARNESSES | methods::LIST_MODELS) {
                self.reads
                    .lock()
                    .unwrap()
                    .push((method.into(), params.clone()));
                if self.catalog_error == Some(method) {
                    return Err(RpcError::Failed("catalog unavailable".into()));
                }
            }
            let remote = params["targetDeviceId"] == "dev-remote";
            Ok(match method {
                methods::LOCAL_DEVICE => RpcReply::Value(json!({ "deviceId": "dev-local" })),
                methods::ENGINE_INFO => RpcReply::Value(json!({
                    "deviceId": "dev-local", "workspaceScope": "local"
                })),
                methods::WATCH_DEVICES => stream(json!([{
                    "id": "dev-local", "name": "Laptop", "platform": "linux",
                    "lastSeenAt": null
                }, {"id": "dev-remote", "name": "Worker", "platform": "linux", "lastSeenAt": null}])),
                methods::WATCH_SPACES => stream(json!([{
                    "id": "space-1", "deviceId": "dev-local", "path": "/repo/zuse",
                    "gitDetected": true, "createdAt": "2026-09-01T00:00:00Z"
                }, {
                    "id": "space-remote", "deviceId": "dev-remote", "path": "/repo/zuse",
                    "gitDetected": true, "createdAt": "2026-09-01T00:00:00Z"
                }, {
                    "id": "space-unique", "deviceId": "dev-remote", "path": "/repo/unique",
                    "gitDetected": true, "createdAt": "2026-09-01T00:00:00Z"
                }])),
                methods::WATCH_CHATS => {
                    let mut chats = json!([
                    {
                        "id": "chat-alpha-1", "deviceId": "dev-local", "title": "Alpha",
                        "archived": false, "spaceId": "space-1",
                        "config": { "harness": "claude-code", "model": "opus", "reasoning": null, "sandbox": "workspace-write" },
                        "createdAt": "2026-09-01T00:00:00Z"
                    },
                    {
                        "id": "chat-beta-2", "deviceId": if self.beta_remote { "dev-remote" } else { "dev-local" }, "title": "Beta",
                        "parentChatId": self.beta_parent,
                        "archived": false, "spaceId": "space-1",
                        "createdAt": "2026-09-02T00:00:00Z"
                    }
                    ]);
                    chats
                        .as_array_mut()
                        .unwrap()
                        .extend(self.extra_chats.clone());
                    stream(chats)
                }
                methods::WATCH_SESSIONS => stream(json!([])),
                methods::LIST_HARNESSES if remote => RpcReply::Value(json!([
                    {"id":"codex", "name":"Remote Codex", "installed":true},
                    {"id":"cursor", "name":"Disabled Cursor", "installed":true, "enabled":false}
                ])),
                methods::LIST_HARNESSES if self.proxy_default => RpcReply::Value(json!([
                    {"id":"claude-code","name":"Claude Code","installed":true,"enabled":true},
                    {"id":"cliproxyapi","name":"CLIProxyAPI","installed":true,"enabled":true,
                     "signedIn":true,"claudeDefault":true},
                    {"id":"codex","name":"Codex","installed":true,"enabled":true}
                ])),
                methods::LIST_MODELS if params["harness"] == "cliproxyapi" => {
                    RpcReply::Value(json!([{"id":"claude-proxy-only","label":"Claude via proxy"}]))
                }
                methods::LIST_HARNESSES => RpcReply::Value(json!([
                    { "id": "claude-code", "name": "Claude Code", "supportsSteering": true,
                      "steeringMode": "step-boundary", "reasoningLevels": [], "installed": true, "enabled": true },
                    { "id": "codex", "name": "Codex", "supportsSteering": true,
                      "steeringMode": "turn-boundary", "reasoningLevels": [], "installed": false, "enabled": true }
                ])),
                methods::LIST_MODELS if remote => RpcReply::Value(json!([
                    {"id":"remote-model", "label":"Remote model"}
                ])),
                methods::LIST_MODELS => RpcReply::Value(json!([
                    { "id": "opus", "label": "Opus" }, { "id": "sonnet", "label": "Sonnet" }
                ])),
                methods::FETCH_TOOL_BLOB => {
                    self.reads
                        .lock()
                        .unwrap()
                        .push((method.into(), params.clone()));
                    let text = self.tool_blob.as_deref().unwrap();
                    let page = content_page(
                        text,
                        params["offset"].as_u64().unwrap() as usize,
                        params["limit"].as_u64().unwrap() as usize,
                    )
                    .unwrap();
                    RpcReply::Value(
                        json!({"text":page["content"],"nextOffset":page["nextOffset"],
                        "done":page["done"],"totalBytes":page["totalBytes"]}),
                    )
                }
                methods::WATCH_DOC_MESSAGES if self.content_entries.is_some() => {
                    stream(json!({"reset":self.content_entries}))
                }
                methods::WATCH_DOC_MESSAGES => stream(json!({ "reset": [
                    { "id": "u1", "role": "user", "createdAt": 1, "deviceId": "dev-local",
                      "parts": [{ "kind": "text", "id": "t", "text": "hi" }] },
                    { "id": "a1", "role": "assistant", "createdAt": 2, "deviceId": "dev-local",
                      "status": "complete",
                      "parts": [{ "kind": "text", "id": "t", "text": "hello back" }] }
                ]})),
                methods::PUBLISH_VISUAL => {
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params.clone()));
                    RpcReply::Value(json!({ "id": "v:1", "title": params["title"] }))
                }
                methods::PUBLISH_UI_BLOCK => {
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params.clone()));
                    RpcReply::Value(json!({ "id": "ui:1" }))
                }
                methods::MUTATE | methods::QUEUE_COMMAND | methods::QUEUE_MESSAGE => {
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params));
                    if method == methods::QUEUE_COMMAND
                        && let Some(barrier) = &self.dispatch_barrier
                    {
                        // No dispatch can finish until both chats have work.
                        // A sequential batch deadlocks here, before any waits.
                        barrier.wait().await;
                    }
                    RpcReply::Value(json!({ "commandId": "cmd-1", "id": "q-1" }))
                }
                other => return Err(RpcError::UnknownMethod(other.into())),
            })
        }
    }

    fn tools(world: Arc<World>, origin: Origin) -> Tools {
        let client = memory_client(world);
        Tools::new(Arc::new(Zuse::with_client(client, origin)))
    }

    #[tokio::test]
    async fn automation_tools_fence_project_and_side_chat_before_mutation() {
        use zuse_protocol::automation as a;
        struct AutomationWorld {
            world: World,
            calls: Mutex<Vec<(String, Value)>>,
        }
        #[async_trait]
        impl RpcService for AutomationWorld {
            async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
                if a::handles(method) {
                    self.calls.lock().unwrap().push((method.into(), params));
                    return Ok(RpcReply::Value(match method {
                        a::LIST => json!([]),
                        a::CAPABILITIES => json!({"schedules":true}),
                        a::TEMPLATES => json!([]),
                        _ => json!({"saved":true}),
                    }));
                }
                self.world.handle(method, params).await
            }
        }
        let world = Arc::new(AutomationWorld {
            world: World {
                beta_parent: Some("chat-alpha-1".into()),
                ..Default::default()
            },
            calls: Default::default(),
        });
        let make = |chat: Option<&str>| {
            Tools::new(Arc::new(Zuse::with_client(
                memory_client(world.clone()),
                Origin {
                    chat_id: chat.map(str::to_owned),
                    device_id: Some("dev-local".into()),
                },
            )))
        };
        let parent = make(Some("chat-alpha-1"));
        let catalog = parent.call("automation_catalog", json!({})).await.unwrap();
        assert_eq!(catalog["configExample"]["projectId"], "space-1");
        assert_eq!(catalog["configExample"]["agent"]["model"], "opus");
        world.calls.lock().unwrap().clear();
        assert!(
            parent
                .call("automation_catalog", json!({"project":"space-remote"}))
                .await
                .unwrap_err()
                .contains("current project")
        );
        assert!(
            make(Some("chat-beta-2"))
                .call("automation_catalog", json!({}))
                .await
                .unwrap_err()
                .contains("Side chats")
        );
        assert!(
            make(None)
                .call("automation_catalog", json!({}))
                .await
                .unwrap_err()
                .contains("project is required")
        );
        let mut config = catalog["configExample"].clone();
        config["projectId"] = json!("space-remote");
        assert!(
            parent
                .call("automation_save", json!({"configJson":config.to_string()}))
                .await
                .unwrap_err()
                .contains("current project")
        );
        assert!(world.calls.lock().unwrap().is_empty());
        config["projectId"] = json!("space-1");
        parent
            .call("automation_save", json!({"configJson":config.to_string()}))
            .await
            .unwrap();
        let calls = world.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, a::SAVE);
        assert_eq!(calls[0].1["targetDeviceId"], "dev-local");
        assert_eq!(calls[0].1["config"]["projectId"], "space-1");
    }

    #[tokio::test]
    async fn publication_tools_dispatch_real_rpc_and_preserve_structured_urls() {
        #[derive(Default)]
        struct Capture(Mutex<Vec<(String, Value)>>);
        #[async_trait]
        impl RpcService for Capture {
            async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
                self.0.lock().unwrap().push((method.into(), params));
                Ok(RpcReply::Value(
                    json!({"url":"https://output.example","visibility":"private","revision":2}),
                ))
            }
        }
        let capture = Arc::new(Capture::default());
        let tools = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture.clone()),
            Origin {
                chat_id: Some("chat".into()),
                device_id: None,
            },
        )))
        .with_cloud_computers(true);
        for (name, method) in [
            ("configure_preview", methods::CONFIGURE_PREVIEW),
            ("publish_output", methods::PUBLISH_OUTPUT),
            ("list_publications", methods::LIST_PUBLICATIONS),
            ("unpublish_output", methods::UNPUBLISH_OUTPUT),
        ] {
            assert!(tools.has(name));
            let response = tools
                .call(name, json!({"requestId":"stable"}))
                .await
                .unwrap();
            assert_eq!(response["url"], "https://output.example");
            assert_eq!(capture.0.lock().unwrap().last().unwrap().0, method);
        }
        let outside = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture.clone()),
            Origin::default(),
        )))
        .with_cloud_computers(true);
        assert!(!outside.has("publish_output"));
        assert!(outside.call("publish_output", json!({})).await.is_err());
        assert_eq!(capture.0.lock().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn plugin_calls_are_bound_to_origin_and_reject_invalid_arguments() {
        #[derive(Default)]
        struct Capture(Mutex<Vec<Value>>);
        #[async_trait]
        impl RpcService for Capture {
            async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
                assert_eq!(method, methods::PLUGIN_TOOLS);
                self.0.lock().unwrap().push(params);
                Ok(RpcReply::Value(json!({"ok":true})))
            }
        }
        let capture = Arc::new(Capture::default());
        let agent = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture.clone()),
            Origin {
                chat_id: Some("origin-chat".into()),
                device_id: None,
            },
        )));
        agent.call("plugins_call",json!({"chatId":"other-chat","address":"mail/send","arguments":{"to":"test@example.test"}})).await.unwrap();
        let requests = capture.0.lock().unwrap().clone();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["chatId"], "origin-chat");
        assert_eq!(requests[0]["request"]["action"], "call");
        assert!(
            agent
                .call(
                    "plugins_call",
                    json!({"address":"mail/send","arguments":[]})
                )
                .await
                .is_err()
        );
        assert_eq!(capture.0.lock().unwrap().len(), 1);
        let human = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture.clone()),
            Origin::default(),
        )));
        assert!(!human.has("plugins_call"));
        assert!(human.call("plugins_list", json!({})).await.is_err());
        assert_eq!(capture.0.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn image_tools_exist_only_in_setup_chats_and_a_proposal_shows_its_card() {
        #[derive(Default)]
        struct Capture(Mutex<Vec<(String, Value)>>);
        #[async_trait]
        impl RpcService for Capture {
            async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
                self.0
                    .lock()
                    .unwrap()
                    .push((method.to_owned(), params.clone()));
                Ok(RpcReply::Value(match method {
                    zuse_protocol::machine_setup::METHOD
                        if params["request"]["action"] == "propose" =>
                    {
                        json!({"proposalId":"msp_0123456789abcdef0123456789abcdef","state":"proposed"})
                    }
                    zuse_protocol::machine_setup::METHOD => {
                        json!({"revision":2,"setupScript":"true","repositories":[],"imageState":"ready"})
                    }
                    _ => json!({"id":"ui:1"}),
                }))
            }
        }
        let capture = Arc::new(Capture::default());
        let origin = Origin {
            chat_id: Some("setup-chat".into()),
            device_id: None,
        };
        let plain = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture.clone()),
            origin.clone(),
        )));
        for name in crate::machine_setup::NAMES {
            assert!(!plain.has(name), "{name} outside a setup chat");
        }
        assert!(
            plain
                .call("get_machine_image_config", json!({}))
                .await
                .is_err()
        );
        assert!(capture.0.lock().unwrap().is_empty());
        let setup = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture.clone()),
            origin,
        )))
        .with_machine_setup(true);
        let listed: Vec<Value> = setup.listing();
        for name in crate::machine_setup::NAMES {
            let tool = listed.iter().find(|t| t["name"] == name).unwrap();
            assert_eq!(tool["_meta"]["anthropic/alwaysLoad"], true, "{name}");
        }
        let config = setup
            .call("get_machine_image_config", json!({}))
            .await
            .unwrap();
        assert_eq!(config["revision"], 2);
        let proposed = setup
            .call(
                "propose_machine_image_config",
                json!({"setup_script":"sudo apt-get install -y jq","repositories":["a/b"],"notes":"jq"}),
            )
            .await
            .unwrap();
        assert_eq!(
            proposed["proposalId"],
            "msp_0123456789abcdef0123456789abcdef"
        );
        let calls = capture.0.lock().unwrap().clone();
        assert_eq!(calls[0].1["chatId"], "setup-chat");
        assert_eq!(
            calls[1].1["request"]["setupScript"],
            "sudo apt-get install -y jq"
        );
        assert_eq!(calls[2].0, methods::PUBLISH_UI_BLOCK);
        assert_eq!(
            calls[2].1["spec"],
            "root = MachineImageProposal(\"msp_0123456789abcdef0123456789abcdef\")"
        );
        let tested = setup
            .call("test_setup_script", json!({"setup_script":"echo ready"}))
            .await
            .unwrap();
        assert_eq!(tested["succeeded"], true);
        let output = tested["output"].as_str().unwrap();
        assert_eq!(output.lines().next(), Some("ready"));
        // The real tool also reports warnings about this computer's agent
        // folders. Their permissions are not part of this routing test.
        assert!(
            output
                .lines()
                .skip(1)
                .all(|line| line.starts_with("WARNING: "))
        );
        assert_eq!(capture.0.lock().unwrap().len(), 3, "tests run locally");
    }

    #[tokio::test]
    async fn simulator_tools_bind_origin_and_return_images_over_mcp() {
        #[derive(Default)]
        struct Capture(Mutex<Vec<Value>>);
        #[async_trait]
        impl RpcService for Capture {
            async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
                assert_eq!(method, methods::SIMULATOR_TOOL);
                self.0.lock().unwrap().push(params);
                Ok(RpcReply::Value(
                    json!({"data":"cG5n","width":100,"height":200,"mimeType":"image/png"}),
                ))
            }
        }
        let capture = Arc::new(Capture::default());
        let agent = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture.clone()),
            Origin {
                chat_id: Some("origin".into()),
                device_id: Some("host".into()),
            },
        )));
        assert!(agent.has("device_input"));
        let reply=crate::jsonrpc::handle_request(&agent,json!(1),"tools/call",json!({"name":"device_screenshot","arguments":{"chatId":"other","targetDeviceId":"other-host","deviceId":"ios-id"}})).await;
        assert_eq!(reply["result"]["content"][1]["type"], "image");
        assert_eq!(reply["result"]["content"][1]["data"], "cG5n");
        assert!(reply["result"]["structuredContent"].get("data").is_none());
        let calls = capture.0.lock().unwrap().clone();
        assert_eq!(calls[0]["chatId"], "origin");
        assert_eq!(calls[0]["targetDeviceId"], "host");
        let human = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture),
            Origin::default(),
        )));
        assert!(!human.has("device_list"));
        assert!(human.call("device_list", json!({})).await.is_err());
    }

    #[tokio::test]
    async fn private_secret_tool_is_bound_to_origin() {
        #[derive(Default)]
        struct Capture(Mutex<Vec<Value>>);
        #[async_trait]
        impl RpcService for Capture {
            async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
                assert_eq!(method, methods::REQUEST_PRIVATE_OPERATION);
                self.0.lock().unwrap().push(params);
                Ok(RpcReply::Value(json!({"result":"declined"})))
            }
        }
        let capture = Arc::new(Capture::default());
        let agent = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture.clone()),
            Origin {
                chat_id: Some("origin".into()),
                device_id: Some("host".into()),
            },
        )));
        assert!(agent.has("request_secret"));
        agent.call("request_secret",json!({"chatId":"other","label":"Token","reason":"Access","method":"GET","url":"https://api.github.com/user"})).await.unwrap();
        let requests = capture.0.lock().unwrap().clone();
        assert_eq!(requests[0]["chatId"], "origin");
        assert_eq!(requests[0]["targetDeviceId"], "host");
        let human = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture.clone()),
            Origin::default(),
        )));
        assert!(!human.has("request_secret"));
        assert!(human.call("request_secret", json!({})).await.is_err());
        assert_eq!(capture.0.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn catalog_is_well_formed() {
        let defs = catalog();
        let mut names: Vec<&str> = defs.iter().map(|d| d.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), defs.len(), "tool names must be unique");
        for def in &defs {
            assert_eq!(def.input_schema["type"], "object", "{}", def.name);
            assert!(!def.description.is_empty());
        }
    }

    #[test]
    fn the_show_visual_example_passes_its_own_check() {
        let start = SHOW_VISUAL_DESCRIPTION.find("local s = ui.state").unwrap();
        let end = start
            + SHOW_VISUAL_DESCRIPTION[start..]
                .find("\n\nZuse runs the script")
                .unwrap();
        let report = zuse_visual::check(&SHOW_VISUAL_DESCRIPTION[start..end], 1).unwrap();
        assert_eq!(report.interactions, 2, "both tabs");
    }

    #[tokio::test]
    async fn show_ui_is_offered_only_inside_a_chat_and_validates_first() {
        let world = Arc::new(World::default());
        let outside = tools(world.clone(), Origin::default());
        assert!(!outside.has("show_ui"));

        let inside = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: Some("dev-local".into()),
            },
        );
        assert!(inside.has("show_ui"));
        let invalid = inside
            .call("show_ui", json!({ "spec": "root = Nope()" }))
            .await
            .unwrap_err();
        assert!(invalid.contains("Nope"), "{invalid}");
        assert!(world.writes.lock().unwrap().is_empty(), "nothing published");

        let spec = r#"root = Stat("Requests", "3,000")"#;
        let shown = inside
            .call("show_ui", json!({ "spec": spec }))
            .await
            .unwrap();
        assert_eq!(shown["id"], "ui:1");
        let writes = world.writes.lock().unwrap();
        let (method, params) = writes.last().unwrap();
        assert_eq!(method, methods::PUBLISH_UI_BLOCK);
        assert_eq!(params["chatId"], "chat-alpha-1");
        assert_eq!(params["spec"], spec);
    }

    #[tokio::test]
    async fn plugins_connect_shows_a_live_card_in_the_calling_chat() {
        let world = Arc::new(World::default());
        let outside = tools(world.clone(), Origin::default());
        assert!(!outside.has("plugins_connect"));
        assert!(
            outside
                .call("plugins_connect", json!({"plugin": "linear"}))
                .await
                .is_err()
        );

        let inside = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: Some("dev-local".into()),
            },
        );
        assert!(inside.has("plugins_connect"));
        let blank = inside
            .call("plugins_connect", json!({"plugin": "  "}))
            .await
            .unwrap_err();
        assert!(blank.contains("plugin is required"), "{blank}");
        assert!(world.writes.lock().unwrap().is_empty(), "nothing published");

        inside
            .call(
                "plugins_connect",
                json!({"plugin": " Google \"Calendar\" ", "reason": "So I can book the review."}),
            )
            .await
            .unwrap();
        inside
            .call(
                "plugins_connect",
                json!({"plugin": "linear", "reason": " "}),
            )
            .await
            .unwrap();
        inside
            .call(
                "plugins_connect",
                json!({"plugin": "posthog", "reconnect": true}),
            )
            .await
            .unwrap();
        let writes = world.writes.lock().unwrap();
        let specs: Vec<&str> = writes
            .iter()
            .filter(|(method, _)| method == methods::PUBLISH_UI_BLOCK)
            .map(|(_, params)| params["spec"].as_str().unwrap())
            .collect();
        assert_eq!(
            specs,
            [
                r#"root = Connect("Google \"Calendar\"", "So I can book the review.")"#,
                r#"root = Connect("linear")"#,
                r#"root = Connect("posthog", null, true)"#,
            ]
        );
        assert_eq!(writes[0].1["chatId"], "chat-alpha-1");
    }

    #[test]
    fn the_show_ui_examples_pass_their_own_check() {
        for (_, spec) in zuse_ui_block::EXAMPLES {
            zuse_ui_block::validate(spec).unwrap();
            assert!(show_ui_description().contains(spec));
        }
    }

    #[tokio::test]
    async fn show_visual_is_offered_only_inside_a_chat() {
        let world = Arc::new(World::default());
        let outside = tools(world.clone(), Origin::default());
        assert!(!outside.has("show_visual"));
        assert!(
            outside
                .call(
                    "show_visual",
                    json!({ "script": "return ui.text 'x'", "title": "x" })
                )
                .await
                .is_err()
        );

        let inside = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: Some("dev-local".into()),
            },
        );
        assert!(inside.has("show_visual"));
        // The guidance names every color the runtime accepts.
        for name in zuse_visual::TOKEN_NAMES {
            assert!(SHOW_VISUAL_DESCRIPTION.contains(name), "{name}");
        }
        let shown = inside
            .call(
                "show_visual",
                json!({ "script": "return ui.text 'chart'", "title": "Chart" }),
            )
            .await
            .unwrap();
        assert_eq!(shown["visual"]["title"], "Chart");
        let writes = world.writes.lock().unwrap();
        let (method, params) = writes.last().unwrap();
        assert_eq!(method, methods::PUBLISH_VISUAL);
        assert_eq!(params["chatId"], "chat-alpha-1");
        assert_eq!(params["script"], "return ui.text 'chart'");
    }

    #[tokio::test]
    async fn full_content_pages_recover_large_tool_data_without_reasoning() {
        let output = "🦀\"\n\\".repeat(180_000);
        let entry: zuse_doc::SessionMessageEntry = serde_json::from_value(json!({
            "id":"huge", "role":"assistant", "status":"aborted",
            "createdAt":0,"deviceId":"device","parts":[
                {"kind":"text","id":"text","text":"visible"},
                {"kind":"reasoning","id":"private","text":"private reasoning sentinel"},
                {"kind":"tool","id":"tool","call":{"kind":"exec","command":"echo test"},
                    "output":output,"resolved":true,"isError":true}
            ]
        }))
        .unwrap();
        let before = entry.clone();
        let content = serde_json::to_string(&VisibleMessage(&entry)).unwrap();
        assert!(content.len() > 1_048_576);
        assert!(!content.contains("private reasoning sentinel"));
        let world = Arc::new(World {
            content_entries: Some(json!([entry])),
            ..Default::default()
        });
        let tools = tools(world, Origin::default());
        let mut recovered = String::new();
        let mut offset = 0;
        loop {
            let page = tools
                .call(
                    "read_chat",
                    json!({"chat":"alpha", "message_id":"huge",
                "content_offset":offset, "content_limit":8000}),
                )
                .await
                .unwrap();
            assert!(serde_json::to_vec(&page).unwrap().len() <= 64_000);
            recovered.push_str(page["content"].as_str().unwrap());
            let next = page["nextOffset"].as_u64().unwrap() as usize;
            assert!(next > offset);
            offset = next;
            if page["done"] == true {
                break;
            }
        }
        assert_eq!(recovered, content);
        let parsed: Value = serde_json::from_str(&recovered).unwrap();
        assert_eq!(parsed["parts"][1]["output"], output);
        assert_eq!(parsed["status"], "aborted");
        assert_eq!(entry, before);
        let crab = recovered.find('🦀').unwrap();
        assert!(
            tools
                .call(
                    "read_chat",
                    json!({"chat":"alpha","message_id":"huge",
            "content_offset":crab + 1})
                )
                .await
                .is_err()
        );
        assert!(content_page("🦀", 1, 4).is_err());
        assert!(content_page("abc", 4, 4).is_err());
        let escaped = content_page(&"\u{0000}".repeat(8000), 0, 8000).unwrap();
        assert!(serde_json::to_vec(&escaped).unwrap().len() <= 64_000);
    }

    #[tokio::test]
    async fn read_chat_pages_exact_ids_and_saved_sidecar_references() {
        let world = Arc::new(World {
            beta_remote: true,
            content_entries: Some(json!([
                {"id":"a1","role":"assistant","createdAt":0,"deviceId":"dev-local",
                 "parts":[{"kind":"text","id":"t","text":"visible"}]},
                {"id":"continued","role":"assistant","continuationOf":"a1",
                 "createdAt":1,"deviceId":"dev-local","parts":[
                    {"kind":"tool","id":"tool","call":{"kind":"exec","command":"echo test"},
                     "output":"summary only","outputRef":"chat-beta-2/tool","resolved":true}
                 ]}
            ])),
            tool_blob: Some("🦀 full output\n".repeat(10_000)),
            ..Default::default()
        });
        let tools = tools(world.clone(), Origin::default());
        let ids = tools
            .call(
                "read_chat",
                json!({"chat":"beta","message_ids_only":true,"limit":1}),
            )
            .await
            .unwrap();
        assert_eq!(ids["messageIds"], json!(["continued"]));
        assert_eq!(ids["olderRemaining"], 1);
        let content = tools
            .call("read_chat", json!({"chat":"beta","message_id":"continued"}))
            .await
            .unwrap();
        let parsed: Value = serde_json::from_str(content["content"].as_str().unwrap()).unwrap();
        assert_eq!(parsed["parts"][0]["outputRef"], "chat-beta-2/tool");
        let mut recovered = String::new();
        let mut offset = 0;
        loop {
            let page = tools
                .call(
                    "read_chat",
                    json!({"chat":"beta","message_id":"continued",
                "tool_part_id":"tool","content_offset":offset,"content_limit":8000}),
                )
                .await
                .unwrap();
            assert!(serde_json::to_vec(&page).unwrap().len() <= 64_000);
            recovered.push_str(page["content"].as_str().unwrap());
            offset = page["nextOffset"].as_u64().unwrap();
            if page["done"] == true {
                break;
            }
        }
        assert_eq!(&recovered, world.tool_blob.as_ref().unwrap());
        assert!(
            world
                .reads
                .lock()
                .unwrap()
                .iter()
                .all(|(_, params)| params["blobRef"] == "chat-beta-2/tool"
                    && params["targetDeviceId"] == "dev-remote")
        );
        assert!(
            tools
                .call(
                    "read_chat",
                    json!({"chat":"beta","message_id":"continued","tool_part_id":"other"})
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn list_and_read_chats() {
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let listed = tools.call("list_chats", json!({})).await.unwrap();
        assert_eq!(listed["total"], 2);
        // Newest activity first: Beta was created later.
        assert_eq!(listed["chats"][0]["title"], "Beta");
        assert_eq!(listed["chats"][1]["project"]["name"], "zuse");
        assert_eq!(listed["chats"][1]["status"], "idle");

        let read = tools
            .call("read_chat", json!({ "chat": "alpha" }))
            .await
            .unwrap();
        assert_eq!(read["total"], 2);
        assert_eq!(read["messages"][1]["text"], "hello back");

        let read = tools
            .call("read_chat", json!({ "chat": "chat-alpha", "limit": 1 }))
            .await
            .unwrap();
        assert_eq!(read["returned"], 1);
        assert_eq!(read["olderRemaining"], 1);
        assert_eq!(read["messages"][0]["id"], "a1");
    }

    #[tokio::test]
    async fn send_attributes_and_refuses_self() {
        let world = Arc::new(World::default());
        let tools = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-beta-2".into()),
                device_id: Some("dev-local".into()),
            },
        );
        let err = tools
            .call("send_message", json!({ "chat": "beta", "text": "loop" }))
            .await
            .unwrap_err();
        assert!(err.contains("own chat"), "{err}");

        let sent = tools
            .call(
                "send_message",
                json!({ "chat": "alpha", "text": "please review" }),
            )
            .await
            .unwrap();
        assert_eq!(sent["sent"]["delivery"], "run");
        let writes = world.writes.lock().unwrap();
        let (method, params) = writes.last().expect("a queued command");
        assert_eq!(method, methods::QUEUE_COMMAND);
        assert_eq!(params["chatId"], "chat-alpha-1");
        assert_eq!(params["command"]["kind"], "run");
        let prompt = params["command"]["request"]["prompt"].as_str().unwrap();
        assert!(
            prompt.starts_with("[Message from Zuse chat Beta (chat-bet)"),
            "{prompt}"
        );
        assert!(prompt.ends_with("please review"));
        assert!(prompt.contains("tool, chat chat-beta-2.]"), "{prompt}");
        assert_eq!(params["command"]["request"]["cwd"], "/repo/zuse");
        assert_eq!(params["command"]["request"]["harness"], "claude-code");
        assert_eq!(params["command"]["request"]["model"], "opus");
    }

    #[tokio::test]
    async fn replies_use_the_full_id_with_multiple_voice_orchestrators() {
        let first = "voice-orchestrator-11111111-1111-4111-8111-111111111111";
        let second = "voice-orchestrator-22222222-2222-4222-8222-222222222222";
        let world = Arc::new(World {
            extra_chats: [first, second]
                .into_iter()
                .map(|id| {
                    json!({
                        "id": id, "deviceId": "dev-local", "title": "Voice session",
                        "archived": false, "createdAt": "2026-10-01T00:00:00Z"
                    })
                })
                .collect(),
            ..Default::default()
        });
        let orchestrator = tools(
            world.clone(),
            Origin {
                chat_id: Some(second.into()),
                device_id: None,
            },
        );
        let error = orchestrator
            .zuse
            .resolve_chat("voice-or")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("2 chats start with"), "{error}");
        orchestrator
            .call(
                "send_message",
                json!({
                    "chat": "alpha", "text": "please review"
                }),
            )
            .await
            .unwrap();
        let reply_id = {
            let writes = world.writes.lock().unwrap();
            let prompt = writes.last().unwrap().1["command"]["request"]["prompt"]
                .as_str()
                .unwrap();
            prompt
                .split_once("tool, chat ")
                .unwrap()
                .1
                .split_once(".]\n\n")
                .unwrap()
                .0
                .to_owned()
        };
        assert_eq!(reply_id, second);
        let worker = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: None,
            },
        );
        worker
            .call(
                "send_message",
                json!({
                    "chat": reply_id, "text": "review complete"
                }),
            )
            .await
            .unwrap();
        let writes = world.writes.lock().unwrap();
        assert_eq!(writes.last().unwrap().1["chatId"], second);
    }

    #[tokio::test]
    async fn auto_steers_busy_chats_even_at_turn_boundaries_or_after_long_quiet_tools() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        let chats = tools.zuse.chats().await.unwrap();
        let session = Session {
            chat_id: chats[0].id.clone(),
            device_id: "dev-local".into(),
            status: SessionStatus::Working,
            started_at: None,
            updated_at: chrono::Utc::now() - chrono::Duration::minutes(10),
            last_completed_turn_automatic: false,
            last_completed_turn_at: None,
            last_urgent_at: None,
            last_completed_turn: None,
            running_subagents: 0,
            awaiting_input: None,
            background_tasks: Vec::new(),
            notice: None,
        };
        // No mid-turn capability is required for a live mailbox delivery.
        let sent = tools
            .deliver(
                &chats[0],
                None,
                &[],
                Some(&session),
                "follow up".into(),
                "auto",
            )
            .await
            .unwrap();
        assert_eq!(sent["delivery"], "steer");
        let writes = world.writes.lock().unwrap();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, methods::QUEUE_COMMAND);
        assert_eq!(writes[0].1["command"]["kind"], "steer");
    }

    #[tokio::test]
    async fn create_chat_without_an_agent_uses_the_computers_claude_default() {
        let world = Arc::new(World {
            proxy_default: true,
            ..Default::default()
        });
        let tools = tools(world.clone(), Origin::default());
        let listed = tools.call("list_harnesses", json!({})).await.unwrap();
        let marked = listed["harnesses"].as_array().unwrap().iter();
        let marked = marked.filter(|row| row["claudeDefault"] == true);
        assert_eq!(
            marked.map(|row| &row["id"]).collect::<Vec<_>>(),
            ["cliproxyapi"]
        );
        let listing = tools.listing();
        let create_chat = listing.iter().find(|tool| tool["name"] == "create_chat");
        let harness = &create_chat.unwrap()["inputSchema"]["properties"]["harness"];
        assert!(
            harness["description"]
                .as_str()
                .unwrap()
                .contains("claudeDefault"),
            "the tool says what an omitted harness uses: {harness}"
        );
        let err = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "model": "sonnet", "prompt": "hello" }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("not offered"), "{err}");
        tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "model": "claude-proxy-only", "prompt": "hello" }),
            )
            .await
            .unwrap();
        let writes = world.writes.lock().unwrap();
        let (create, run) = (&writes[0].1["config"], &writes[1].1["command"]["request"]);
        assert_eq!(
            [&create["harness"], &run["harness"]],
            [&json!("cliproxyapi"); 2],
            "a chat that names no agent runs on the Claude entry its computer defaults to"
        );
        assert_eq!(
            [&create["modelOptions"], &run["modelOptions"]],
            [&json!({}); 2]
        );
    }

    #[tokio::test]
    async fn create_chat_writes_the_row_and_validates_model() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        let err = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "model": "nope" }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("not offered"), "{err}");

        let created = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "model": "sonnet", "title": "Review", "prompt": "go" }),
            )
            .await
            .unwrap();
        let chat_id = created["chatId"].as_str().unwrap().to_owned();
        let writes = world.writes.lock().unwrap();
        assert_eq!(writes.len(), 3, "createChat, renameChat, run");
        assert_eq!(writes[0].1["op"], "createChat");
        assert_eq!(writes[0].1["chatId"], chat_id);
        assert_eq!(writes[0].1["spaceId"], "space-1");
        assert!(
            writes[0].1.get("parentChatId").is_none(),
            "no origin, no parent"
        );
        assert_eq!(writes[0].1["config"]["harness"], "claude-code");
        assert_eq!(writes[0].1["config"]["model"], "sonnet");
        assert_eq!(writes[1].1["op"], "renameChat");
        assert_eq!(writes[2].0, methods::QUEUE_COMMAND);
        assert_eq!(writes[2].1["command"]["request"]["prompt"], "go");
    }

    #[tokio::test]
    async fn create_chat_records_the_origin_as_parent() {
        let world = Arc::new(World::default());
        let tools = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-beta-2".into()),
                device_id: None,
            },
        );
        let created = tools
            .call("create_chat", json!({ "project": "space-1" }))
            .await
            .unwrap();
        assert_eq!(created["parentChatId"], "chat-beta-2");
        assert_eq!(
            world.writes.lock().unwrap()[0].1["parentChatId"],
            "chat-beta-2"
        );

        // An explicit parent (by title) overrides the origin.
        let created = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "parent": "Alpha" }),
            )
            .await
            .unwrap();
        assert_eq!(created["parentChatId"], "chat-alpha-1");
        let err = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "parent": "nope" }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("no chat matches"), "{err}");
    }

    #[tokio::test]
    async fn wait_on_an_idle_chat_returns_immediately() {
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let waited = tools
            .call(
                "wait_for_turn",
                json!({ "chat": "alpha", "timeout_secs": 5 }),
            )
            .await
            .unwrap();
        assert_eq!(waited["turn"]["outcome"], "completed");
        assert_eq!(waited["turn"]["replies"][0]["text"], "hello back");
    }

    #[tokio::test]
    async fn send_with_wait_keeps_waiting_until_a_turn_lands() {
        // The stub never grows a session row, so a send-then-wait must run
        // to its deadline rather than declaring the (unstarted) run done.
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let started = std::time::Instant::now();
        let sent = tools
            .call(
                "send_message",
                json!({ "chat": "alpha", "text": "hi", "wait": true, "timeout_secs": 1 }),
            )
            .await
            .unwrap();
        assert_eq!(sent["turn"]["outcome"], "timedOut");
        assert!(started.elapsed() >= Duration::from_millis(900));
    }

    #[tokio::test]
    async fn batches_dispatch_all_chats_before_waiting_and_keep_partial_results() {
        for (name, requests) in [
            (
                "create_chats",
                json!([
                    {"prompt": "first", "wait": true, "timeout_secs": 1},
                    {"harness": "not-a-harness"},
                    {"prompt": "second", "wait": true, "timeout_secs": 1},
                ]),
            ),
            (
                "send_messages",
                json!([
                    {"chat": "alpha", "text": "first", "wait": true, "timeout_secs": 1},
                    {"chat": "missing", "text": "invalid"},
                    {"chat": "beta", "text": "second", "wait": true, "timeout_secs": 1},
                ]),
            ),
        ] {
            let world = Arc::new(World {
                dispatch_barrier: Some(tokio::sync::Barrier::new(2)),
                ..Default::default()
            });
            let tools = tools(world.clone(), Origin::default());
            let reply = tokio::time::timeout(
                Duration::from_secs(3),
                crate::jsonrpc::handle_request(
                    &tools,
                    json!(42),
                    "tools/call",
                    json!({"name": name, "arguments": {"requests": requests}}),
                ),
            )
            .await
            .expect("both dispatches must proceed while other requests are waiting");
            assert_eq!(reply["result"]["isError"], false, "{reply}");
            let results = &reply["result"]["structuredContent"]["results"];
            for i in [0, 2] {
                assert_eq!(results[i]["index"], i);
                assert_eq!(results[i]["isError"], false, "{reply}");
                assert_eq!(results[i]["result"]["turn"]["outcome"], "timedOut");
            }
            assert_eq!(results[1]["index"], 1);
            assert_eq!(results[1]["isError"], true);
            let writes = world.writes.lock().unwrap();
            let dispatched: Vec<_> = writes
                .iter()
                .filter(|(method, _)| method == methods::QUEUE_COMMAND)
                .collect();
            assert_eq!(dispatched.len(), 2);
            assert_ne!(dispatched[0].1["chatId"], dispatched[1].1["chatId"]);
        }
    }

    #[tokio::test]
    async fn invalid_batch_sizes_have_no_side_effects() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        for name in ["create_chats", "send_messages"] {
            for requests in [vec![], vec![json!({"prompt": "hello"}); MAX_BATCH + 1]] {
                assert!(
                    tools
                        .call(name, json!({"requests": requests}))
                        .await
                        .is_err()
                );
            }
        }
        assert!(world.writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn side_chats_cannot_create_chats_or_be_parents() {
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            ..Default::default()
        });
        let side = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-beta-2".into()),
                device_id: None,
            },
        );
        for args in [json!({}), json!({"parent":"Alpha"}), json!({"kind":"chat"})] {
            assert!(
                side.call("create_chat", args)
                    .await
                    .unwrap_err()
                    .contains("Side chats cannot")
            );
        }
        let batch = side
            .call(
                "create_chats",
                json!({"requests":[{}, {"parent":"Alpha"}, {"kind":"chat"}]}),
            )
            .await
            .unwrap();
        assert!(
            batch["results"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["isError"] == true)
        );
        let root = tools(world.clone(), Origin::default());
        assert!(
            root.call("create_chat", json!({"parent":"Beta"}))
                .await
                .unwrap_err()
                .contains("child of a side chat")
        );
        assert!(world.writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn kinds_preserve_defaults_and_reject_invalid_arguments_before_writing() {
        let world = Arc::new(World::default());
        let root = tools(world.clone(), Origin::default());
        for args in [
            json!({"kind":"side"}),
            json!({"kind":"unknown"}),
            json!({"kind":"chat", "parent":"Alpha", "title":"must not write"}),
        ] {
            assert!(root.call("create_chat", args).await.is_err());
        }
        assert!(world.writes.lock().unwrap().is_empty());
        let from_chat = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: None,
            },
        );
        for (args, kind, parent) in [
            (json!({"kind":"chat"}), "chat", Value::Null),
            (json!({"kind":"chat", "parent":"  "}), "chat", Value::Null),
            (json!({"kind":"side"}), "side", json!("chat-alpha-1")),
            (json!({}), "side", json!("chat-alpha-1")),
            (json!({"parent":"Beta"}), "side", json!("chat-beta-2")),
        ] {
            let created = from_chat.call("create_chat", args).await.unwrap();
            assert_eq!(created["kind"], kind);
            assert_eq!(created["parentChatId"], parent);
            let writes = world.writes.lock().unwrap();
            let row = &writes.last().unwrap().1;
            if kind == "chat" {
                assert!(row.get("parentChatId").is_none());
            } else {
                assert_eq!(row["parentChatId"], parent);
            }
        }
        assert_eq!(
            root.call("create_chat", json!({})).await.unwrap()["kind"],
            "chat"
        );
        assert_eq!(
            root.call("create_chat", json!({"kind":"side", "parent":"Alpha"}))
                .await
                .unwrap()["kind"],
            "side"
        );
    }

    #[tokio::test]
    async fn project_and_device_resolution_scopes_names_and_exact_paths() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        for args in [
            json!({"project":"zuse"}),
            json!({"project":"/repo/zuse"}),
            json!({"project":"space-1", "device":"Worker"}),
            json!({"project":"missing", "device":"Worker"}),
            json!({"device":"missing"}),
        ] {
            let error = tools.call("create_chat", args).await.unwrap_err();
            assert!(world.writes.lock().unwrap().is_empty(), "{error}");
        }
        let error = tools
            .call("create_chat", json!({"project":"/repo/zuse"}))
            .await
            .unwrap_err();
        for candidate in ["space-1", "space-remote", "dev-local", "dev-remote"] {
            assert!(error.contains(candidate), "{error}");
        }
        for project in ["zuse", "/repo/zuse", "space-remote"] {
            let created = tools
                .call("create_chat", json!({"project":project,"device":"Worker"}))
                .await
                .unwrap();
            assert_eq!(created["deviceId"], "dev-remote");
            assert_eq!(created["project"]["id"], "space-remote");
            assert_eq!(created["harness"], "codex");
        }
        let created = tools
            .call("create_chat", json!({"project":"unique"}))
            .await
            .unwrap();
        assert_eq!(created["deviceId"], "dev-remote");
        let created = tools
            .call("create_chat", json!({"device":"dev-remote"}))
            .await
            .unwrap();
        assert!(created["project"].is_null());
        assert_eq!(created["deviceId"], "dev-remote");
        let created = tools.call("create_chat", json!({})).await.unwrap();
        assert_eq!(created["deviceId"], "dev-local");
    }

    #[tokio::test]
    async fn discovery_and_creation_use_the_selected_hosts_catalogs() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        assert_eq!(
            tools.call("list_projects", json!({})).await.unwrap()["projects"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        let projects = tools
            .call("list_projects", json!({"device":"Worker"}))
            .await
            .unwrap();
        assert_eq!(projects["projects"].as_array().unwrap().len(), 2);
        assert!(
            projects["projects"]
                .as_array()
                .unwrap()
                .iter()
                .all(|p| p["deviceId"] == "dev-remote")
        );
        assert_eq!(
            tools.call("list_harnesses", json!({})).await.unwrap()["harnesses"][0]["id"],
            "claude-code"
        );
        assert_eq!(
            tools
                .call("list_harnesses", json!({"device":"Worker"}))
                .await
                .unwrap()["harnesses"][0]["id"],
            "codex"
        );
        assert_eq!(
            tools
                .call("list_models", json!({"harness":"codex", "device":"Worker"}))
                .await
                .unwrap()["models"][0]["id"],
            "remote-model"
        );
        assert_eq!(
            tools
                .call("list_models", json!({"harness":"claude-code"}))
                .await
                .unwrap()["models"][0]["id"],
            "opus"
        );
        for args in [
            json!({"device":"Worker", "harness":"claude-code"}),
            json!({"device":"Worker", "harness":"cursor"}),
            json!({"device":"Laptop", "harness":"codex"}),
            json!({"device":"Laptop", "harness":"mock"}),
            json!({"device":"Worker", "harness":"codex", "model":"opus"}),
        ] {
            assert!(tools.call("create_chat", args).await.is_err());
            assert!(world.writes.lock().unwrap().is_empty());
        }
        let created = tools
            .call(
                "create_chat",
                json!({"device":"Worker", "harness":"codex", "model":"remote-model"}),
            )
            .await
            .unwrap();
        assert_eq!(created["harness"], "codex");
        assert_eq!(created["model"], "remote-model");
        for method in [methods::LIST_HARNESSES, methods::LIST_MODELS] {
            let broken = Arc::new(World {
                catalog_error: Some(method),
                ..Default::default()
            });
            let tools = self::tools(broken.clone(), Origin::default());
            let error = tools
                .call(
                    "create_chat",
                    json!({"device":"Worker", "model":"remote-model"}),
                )
                .await
                .unwrap_err();
            assert!(
                error.contains("dev-remote") && error.contains("catalog unavailable"),
                "{error}"
            );
            assert!(broken.writes.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn remote_send_selects_the_remote_default_harness() {
        let world = Arc::new(World {
            beta_remote: true,
            ..Default::default()
        });
        let tools = tools(world.clone(), Origin::default());
        tools
            .call("send_message", json!({"chat":"Beta", "text":"go"}))
            .await
            .unwrap();
        assert_eq!(
            world.reads.lock().unwrap().last().unwrap().1["targetDeviceId"],
            "dev-remote"
        );
        assert_eq!(
            world.writes.lock().unwrap().last().unwrap().1["command"]["request"]["harness"],
            "codex"
        );
    }

    #[tokio::test]
    async fn mixed_batch_preserves_order_and_errors_per_request() {
        let world = Arc::new(World::default());
        let tools = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: None,
            },
        );
        let result = tools
            .call(
                "create_chats",
                json!({"requests":[
                    {"kind":"chat", "device":"Worker", "project":"zuse"},
                    {"kind":"chat", "parent":"Alpha"},
                    {"kind":"side", "project":"space-1"},
                    {"kind":"bogus"}
                ]}),
            )
            .await
            .unwrap();
        let results = &result["results"];
        assert_eq!(results[0]["result"]["kind"], "chat");
        assert_eq!(results[0]["result"]["deviceId"], "dev-remote");
        assert_eq!(results[1]["isError"], true);
        assert_eq!(results[2]["result"]["kind"], "side");
        assert_eq!(results[2]["result"]["parentChatId"], "chat-alpha-1");
        assert_eq!(results[3]["isError"], true);
        for i in 0..4 {
            assert_eq!(results[i]["index"], i);
        }
        assert_eq!(world.writes.lock().unwrap().len(), 2);
    }

    /// Sessions and transcripts are independently delivered. The command reply
    /// is deliberately slow, so the assistant starts before QueueCommand returns.
    struct DelayedTurn {
        world: World,
        sent: Mutex<Option<(i64, Instant, String)>>,
        reply_delay: Duration,
        never_reply: bool,
        /// Host clock offset: a remote engine stamps createdAt on its own clock.
        host_skew_millis: i64,
    }

    #[async_trait]
    impl RpcService for DelayedTurn {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            match method {
                methods::WATCH_CHATS => {
                    let reply = self.world.handle(method, params).await?;
                    let RpcReply::Stream(mut rows) = reply else {
                        unreachable!()
                    };
                    let mut rows = rows.next().await.unwrap();
                    if let Some((_, _, chat)) = self.sent.lock().unwrap().as_ref()
                        && chat != "chat-beta-2"
                    {
                        rows.as_array_mut().unwrap().push(json!({
                            "id": chat, "deviceId":"dev-remote", "archived":false,
                            "createdAt":chrono::Utc::now(), "config":{"harness":"codex", "sandbox":"workspace-write"}
                        }));
                    }
                    Ok(stream(rows))
                }
                methods::QUEUE_COMMAND => {
                    let reply = self.world.handle(method, params.clone()).await?;
                    *self.sent.lock().unwrap() = Some((
                        now_millis(),
                        Instant::now(),
                        params["chatId"].as_str().unwrap().into(),
                    ));
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    Ok(reply)
                }
                methods::WATCH_SESSIONS => {
                    let sent = self.sent.lock().unwrap().clone();
                    let Some((_, _, chat)) = sent else {
                        return Ok(stream(json!([])));
                    };
                    Ok(RpcReply::Stream(
                        futures::stream::once(async { json!([]) })
                            .chain(futures::stream::once(async move {
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                json!([{"chatId":chat, "deviceId":"dev-remote", "status":"idle",
                                "updatedAt":chrono::Utc::now(), "lastCompletedTurn":"new-turn"}])
                            }))
                            .boxed(),
                    ))
                }
                methods::WATCH_DOC_MESSAGES => {
                    let sent = self.sent.lock().unwrap().clone();
                    // Only the existing chat has history. Its previous reply
                    // shares the send's timestamp, so only its id tells them apart.
                    let mut messages = json!([]);
                    if params["chatId"] == "chat-beta-2" {
                        let created_at = sent.as_ref().map_or_else(now_millis, |(t, _, _)| *t);
                        messages.as_array_mut().unwrap().push(json!({
                            "id":"previous-reply", "role":"assistant", "createdAt":created_at,
                            "deviceId":"dev-remote", "status":"complete", "parts":[{"kind":"text", "id":"t", "text":"old reply"}]
                        }));
                    }
                    if let Some((timestamp, started, _)) = sent
                        && started.elapsed() >= self.reply_delay
                        && !self.never_reply
                    {
                        messages.as_array_mut().unwrap().push(json!({
                            "id":"new-reply", "role":"assistant", "createdAt":timestamp + self.host_skew_millis,
                            "deviceId":"dev-remote", "status":"complete", "parts":[{"kind":"text", "id":"t", "text":"new reply"}]
                        }));
                    }
                    Ok(stream(json!({"reset":messages})))
                }
                _ => self.world.handle(method, params).await,
            }
        }
    }

    #[tokio::test]
    async fn wait_allows_a_missing_session_and_a_late_remote_transcript() {
        for create in [true, false] {
            let service = Arc::new(DelayedTurn {
                world: World {
                    beta_remote: true,
                    ..Default::default()
                },
                sent: Mutex::new(None),
                reply_delay: Duration::from_millis(450),
                never_reply: false,
                host_skew_millis: 0,
            });
            let tools = Tools::new(Arc::new(Zuse::with_client(
                memory_client(service),
                Origin::default(),
            )));
            let (name, args) = if create {
                (
                    "create_chat",
                    json!({"kind":"chat", "device":"Worker", "prompt":"go", "wait":true, "timeout_secs":2}),
                )
            } else {
                (
                    "send_message",
                    json!({"chat":"Beta", "text":"go", "wait":true, "timeout_secs":2}),
                )
            };
            let result = tools.call(name, args).await.unwrap();
            assert_eq!(result["turn"]["outcome"], "completed", "{result}");
            assert_eq!(
                result["turn"]["replies"].as_array().unwrap().len(),
                1,
                "{result}"
            );
            assert_eq!(result["turn"]["replies"][0]["text"], "new reply");
        }
    }

    #[tokio::test]
    async fn standalone_wait_after_nonblocking_send_keeps_the_send_baseline() {
        for create in [true, false] {
            let service = Arc::new(DelayedTurn {
                world: World {
                    beta_remote: true,
                    ..Default::default()
                },
                sent: Mutex::new(None),
                reply_delay: Duration::from_millis(450),
                never_reply: false,
                host_skew_millis: 0,
            });
            let tools = Tools::new(Arc::new(Zuse::with_client(
                memory_client(service),
                Origin::default(),
            )));
            let sent = if create {
                tools
                    .call(
                        "create_chat",
                        json!({"kind":"chat", "device":"Worker", "prompt":"go", "wait":false}),
                    )
                    .await
                    .unwrap()
            } else {
                tools
                    .call(
                        "send_message",
                        json!({"chat":"Beta", "text":"go", "wait":false}),
                    )
                    .await
                    .unwrap()
            };
            let result = tools
                .call(
                    "wait_for_turn",
                    json!({"chat":sent["chatId"], "timeout_secs":2}),
                )
                .await
                .unwrap();
            assert_eq!(result["turn"]["outcome"], "completed", "{result}");
            assert_eq!(result["turn"]["replies"].as_array().unwrap().len(), 1);
            assert_eq!(result["turn"]["replies"][0]["text"], "new reply");
        }
    }

    /// A remote host stamps replies on its own clock. One running behind the
    /// caller must not hide the reply to this send.
    #[tokio::test]
    async fn wait_returns_the_reply_from_a_host_whose_clock_is_behind() {
        for create in [true, false] {
            let service = Arc::new(DelayedTurn {
                world: World {
                    beta_remote: true,
                    ..Default::default()
                },
                sent: Mutex::new(None),
                reply_delay: Duration::from_millis(100),
                never_reply: false,
                host_skew_millis: -30_000,
            });
            let tools = Tools::new(Arc::new(Zuse::with_client(
                memory_client(service),
                Origin::default(),
            )));
            let (name, args) = if create {
                (
                    "create_chat",
                    json!({"kind":"chat", "device":"Worker", "prompt":"go", "wait":true, "timeout_secs":2}),
                )
            } else {
                (
                    "send_message",
                    json!({"chat":"Beta", "text":"go", "wait":true, "timeout_secs":2}),
                )
            };
            let result = tools.call(name, args).await.unwrap();
            assert_eq!(result["turn"]["outcome"], "completed", "{result}");
            let replies = result["turn"]["replies"].as_array().unwrap();
            assert!(replies.iter().any(|r| r["text"] == "new reply"), "{result}");
        }
    }

    #[tokio::test]
    async fn completed_session_without_new_transcript_times_out_without_old_reply() {
        let service = Arc::new(DelayedTurn {
            world: World {
                beta_remote: true,
                ..Default::default()
            },
            sent: Mutex::new(None),
            reply_delay: Duration::ZERO,
            never_reply: true,
            host_skew_millis: 0,
        });
        let tools = Tools::new(Arc::new(Zuse::with_client(
            memory_client(service),
            Origin::default(),
        )));
        let result = tools
            .call(
                "send_message",
                json!({"chat":"Beta", "text":"go", "wait":true, "timeout_secs":1}),
            )
            .await
            .unwrap();
        assert_eq!(result["turn"]["outcome"], "timedOut");
        assert_eq!(result["turn"]["replies"], json!([]));
    }

    #[tokio::test]
    async fn remote_replies_do_not_require_synchronized_clocks() {
        for host_skew_millis in [-1_000, 1_000] {
            for wait in [true, false] {
                let service = Arc::new(DelayedTurn {
                    world: World {
                        beta_remote: true,
                        ..Default::default()
                    },
                    sent: Mutex::new(None),
                    reply_delay: Duration::from_millis(450),
                    never_reply: false,
                    host_skew_millis,
                });
                let tools = Tools::new(Arc::new(Zuse::with_client(
                    memory_client(service),
                    Origin::default(),
                )));
                let sent = tools
                    .call(
                        "send_message",
                        json!({
                            "chat":"Beta", "text":"go", "wait":wait, "timeout_secs":2
                        }),
                    )
                    .await
                    .unwrap();
                let result = if wait {
                    sent
                } else {
                    tools
                        .call(
                            "wait_for_turn",
                            json!({
                                "chat":sent["chatId"], "timeout_secs":2
                            }),
                        )
                        .await
                        .unwrap()
                };
                assert_eq!(
                    result["turn"]["outcome"], "completed",
                    "offset={host_skew_millis}, wait={wait}: {result}"
                );
                assert_eq!(
                    result["turn"]["replies"].as_array().unwrap().len(),
                    1,
                    "{result}"
                );
                assert_eq!(result["turn"]["replies"][0]["id"], "new-reply");
            }
        }
    }

    #[tokio::test]
    async fn initialize_and_list_over_jsonrpc() {
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let init = crate::jsonrpc::handle_request(
            &tools,
            json!(1),
            "initialize",
            json!({ "protocolVersion": "2025-03-26" }),
        )
        .await;
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "zuse");
        let list =
            crate::jsonrpc::handle_request(&tools, json!(2), "tools/list", Value::Null).await;
        assert!(list["result"]["tools"].as_array().unwrap().len() >= 10);
        let bad = crate::jsonrpc::handle_request(
            &tools,
            json!(3),
            "tools/call",
            json!({ "name": "nope" }),
        )
        .await;
        assert_eq!(bad["error"]["code"], -32602);
        let whoami = crate::jsonrpc::handle_request(
            &tools,
            json!(4),
            "tools/call",
            json!({ "name": "whoami" }),
        )
        .await;
        assert_eq!(whoami["result"]["isError"], false);
        assert_eq!(
            whoami["result"]["structuredContent"]["localDeviceId"],
            "dev-local"
        );
    }
}
