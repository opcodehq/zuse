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
pub const EXTERNAL_READ_TOOLS: &[&str] = &[
    "whoami",
    "list_devices",
    "list_projects",
    "list_harnesses",
    "list_models",
    "list_chats",
    "get_chat",
    "read_chat",
    "wait_for_turn",
];
pub const EXTERNAL_WRITE_TOOLS: &[&str] = &[
    "create_chat",
    "create_chats",
    "send_message",
    "send_messages",
    "interrupt_chat",
];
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

/// Intern tools are named `intern_*`; the pre-rename names in
/// `interns::legacy::TOOLS` still route to the same operations for sessions
/// that listed tools before the rename (legacy, remove after one release).
fn intern_tool(name: &str) -> bool {
    name.starts_with("intern_") || zuse_protocol::interns::legacy::current_tool(name).is_some()
}

/// The current name of a tool listed under its pre-rename name.
fn renamed(name: &str) -> &str {
    zuse_protocol::interns::legacy::current_tool(name).unwrap_or(name)
}

/// The intern_command description. Its action list is generated from the
/// command schema, so it names exactly the actions and fields the engine
/// accepts; the prose only adds what the schema can't say.
/// Said beside a list that may lack a model the account can use.
fn unread_note(usable: &zuse_protocol::thread_launch::ThreadModels) -> Option<String> {
    let agents: Vec<_> = usable
        .unread
        .iter()
        .map(|agent| zuse_protocol::thread_launch::harness_id(*agent))
        .collect();
    (!agents.is_empty()).then(|| {
        format!(
            "What {} offers could not be read just now, so a model may be missing here. List again in a moment.",
            agents.join(", ")
        )
    })
}

fn intern_command_description() -> &'static str {
    static DESCRIPTION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DESCRIPTION.get_or_init(|| {
        format!(
            "Apply one Intern command: commandId (new and unique; reuse only to retry a lost result), internId, expectedRevision (optional: the revision you read; it only conflicts when what the action depends on changed since, such as the issue you edit) and action {{type, ...fields}} (an object, or the same object as a JSON string). \
Actions (? = optional): {}. \
Shapes: details = {{title, description, doneCriteria, outOfScope, status, priority, owner {{type: intern | thread (chatId)}}, assigned, parent, dueDate, labels, relations}}; editIssue replaces every field. askUser hands the issue to the user. closeIssue outcome is completed | merged | dropped. delegate worker = {{chatId: zapper-worker-<commandId>, deviceId, spaceId, objective, followups: 0}}, model = {{harness, model, modelOptions?}} and reasoning? decide what the thread runs on, exactly as named (see list_harnesses and list_models; a choice that can't run is refused and says what can; what you leave out follows your own chat where that model has it), base = a ref such as origin/main. The optional worker.queuePosition is computed by the engine (1 = next); omit it from commands. decide decision = {{id, workerChatId, question, answer: null}}. writeFile expectedVersion is the file's current version; SOUL.md, INSTRUCTIONS.md and setIdentity (name, character) are yours (guide/identity.md); the owner controls AGENTS.md and WORKERS.md. \
Returns a compact result: the new revision, the changed issue, worker, decision or file, and a one-line summary. Pass fullState: true to get the whole Intern state instead.",
            zuse_protocol::interns::action_catalog()
        )
    })
}

/// The command schema plus the tool-only `fullState` flag.
fn intern_command_schema() -> Value {
    let mut schema = zuse_protocol::interns::command_schema();
    if let Some(properties) = schema["properties"].as_object_mut() {
        properties.insert(
            "fullState".into(),
            json!({"type": "boolean", "description": "Return the whole Intern state instead of the compact result."}),
        );
    }
    schema
}

/// Compact a command's full-state reply. Anything unexpected passes through.
fn compact_command_result(args: &Value, result: Value) -> Value {
    let Ok(command) = zuse_protocol::interns::parse_command(args.clone()) else {
        return result;
    };
    match serde_json::from_value::<Option<zuse_protocol::interns::Intern>>(result.clone()) {
        Ok(intern) => zuse_protocol::interns::command_summary(&command, intern.as_ref()),
        Err(_) => result,
    }
}

/// intern_events reads only what still needs acknowledging unless the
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

/// intern_issue without an issue reads the compact list of open issues;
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
            zuse_protocol::interns::board_list(&reply, closed)
        }
        _ => reply,
    }
}

/// `pause` is the only switch an Intern has; the engine's call sets either way.
fn automation_request(mut args: Value) -> Value {
    if args["action"] == "pause" {
        args["action"] = json!("setEnabled");
        args["enabled"] = json!(false);
    }
    args
}

fn coordinator_tool(name: &str) -> bool {
    intern_tool(name)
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
                | "team_memory"
                | "plugins_list"
                | "plugins_search"
                | "plugins_schema"
                | "plugins_call"
                | "plugins_create"
                | PLUGINS_CONNECT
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
                    "sandbox": { "type": "string", "enum": ["workspace-write", "auto", "danger-full-access"], "description": "How much the new chat may do without asking. Omit it to use your own chat's access. workspace-write asks the user, auto lets the agent's own reviewer decide, danger-full-access never asks and needs full access in your own chat." },
                    "plan": { "type": "boolean", "default": false, "description": "Start in plan mode: the agent inspects and proposes without changing files." },
                    "title": { "type": "string", "description": "Sidebar title. Otherwise the engine titles it from the first exchange." },
                    "branch": { "type": "string", "description": "Branch label to record on the chat." },
                    "cwd": { "type": "string", "description": "Working directory override (an existing worktree path). Defaults to the project folder." },
                    "worktree": { "type": "boolean", "default": false, "description": "Create an isolated git worktree on a fresh branch for this chat's first prompt (requires a git project/cwd)." },
                    "base_branch": { "type": "string", "description": "Base git ref for worktree creation (defaults to HEAD)." },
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
            "List the user's own computers (their laptop or desktop) this chat can run commands on: role is primary for the computer the user is typing on (the default target) and secondary for their other computers. In a shared workspace chat these are the computers of the member who sent the message you are answering, never anyone else's, and each has owner (their name): call it by their name, like \"Bruno's MacBook\". Includes deviceId, name (refer to computers by this name), platform, whether it is online, shell, OS user and default working directory (cwd). When the user syncs this chat into their local checkout of the repository on a computer, syncedCheckout is that folder and is its default working directory: it holds this chat's tracked files (one way, updated as you edit), so commands there (dev servers, containers, builds, tests) run against your changes. Edit files in this chat's own workspace, not in syncedCheckout. Not needed before run_on_computer, which takes a computer's name.",
            json!({}),
            json!([]),
        ),
        (
            "run_on_computer",
            "Run a command on the user's computer and wait for it, like a normal shell command. Omit computer to use the primary computer (the one the user is typing on). In a shared workspace chat \"the user\" is the member who sent the message you are answering: it runs only on their computers. When the user names one of their computers (\"my Mac\", \"the build box\"), pass that name as computer; no need to list them first. Use another computer only when the user asked for it or the task can only be done there; never as a default or fallback. Without cwd, the command starts in the computer's default working directory: the chat's synced checkout when there is one (see list_attached_computers), else the user's home. The owner approves each command unless they already allowed this chat or that computer: this call waits for their decision and for the command to finish, then returns its output and exit status (or that it was denied or stopped). Long builds and tests can ask for up to 3600 seconds (default 600). If it returns while still waiting, call computer_task_results with its request_id. Never resubmit a request whose outcome is unknown.",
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
        name: "plugins_create",
        description: "Create an HTTP API plugin and check request fixtures without contacting the provider. Workspace chats and automations require explicit sharing after connection. Check availableToChat before claiming access. Never pass credentials or executable source. Each tool requires a passing request fixture. Supports public HTTPS JSON APIs with no auth or a key entered in Zuse's secure UI; OAuth-only APIs require a separately configured provider. Creates an immutable personal draft and shows its Connect card; does not activate it. Changed definitions create a new revision to connect separately.",
        input_schema: serde_json::from_str(include_str!("plugin-adapter-schema.json")).expect("valid adapter tool schema"),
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
Show a connection card for a Zuse plugin in this chat. Use it when the user asks you \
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

/// Validate that `bytes` match one of the visual asset formats advertised by
/// `show_visual`: PNG, JPEG, WebP, Radiance HDR, binary glTF (.glb), or
/// embedded JSON glTF (.gltf).
fn is_allowed_visual_asset(bytes: &[u8]) -> bool {
    // PNG
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return true;
    }
    // JPEG
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return true;
    }
    // WebP (RIFF....WEBP)
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return true;
    }
    // Binary glTF (.glb)
    if bytes.len() >= 12 && &bytes[0..4] == b"glTF" {
        return true;
    }
    // Radiance HDR (.hdr)
    if bytes.starts_with(b"#?RADIANCE") {
        return true;
    }
    // Embedded JSON glTF (.gltf): must be a JSON object with `asset.version`.
    let trimmed = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let trimmed = trimmed.trim_ascii_start();
    if trimmed.starts_with(b"{")
        && let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(trimmed)
        && obj
            .get("asset")
            .and_then(|asset| asset.get("version"))
            .and_then(Value::as_str)
            .is_some()
    {
        return true;
    }
    false
}

/// Allowed canonical root directories for `show_visual` asset reads:
/// 1. The agent's working directory (and its enclosing git repository root, if any).
/// 2. The system temporary directory (plus `/tmp` on Unix).
/// 3. The Zuse data directory's `uploads` folder.
async fn visual_asset_allowed_roots(canonical_cwd: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut roots = vec![canonical_cwd.to_path_buf()];
    if let Some(git_root) = canonical_cwd
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        && git_root != canonical_cwd
    {
        roots.push(git_root.to_path_buf());
    }

    let mut candidates = vec![std::env::temp_dir()];
    #[cfg(unix)]
    candidates.push(std::path::PathBuf::from("/tmp"));

    if let Some(data_dir) = std::env::var_os("ZUSE_DATA_DIR").filter(|v| !v.is_empty()) {
        candidates.push(std::path::PathBuf::from(data_dir).join("uploads"));
    } else {
        #[cfg(windows)]
        {
            if let Some(local) = std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(std::path::PathBuf::from)
                .or_else(|| {
                    std::env::var_os("USERPROFILE")
                        .filter(|v| !v.is_empty())
                        .map(|home| std::path::PathBuf::from(home).join("AppData").join("Local"))
                })
            {
                candidates.push(local.join("Zuse").join("uploads"));
            }
        }
        #[cfg(not(windows))]
        {
            if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
                let home = std::path::PathBuf::from(home);
                candidates.push(home.join(".zuse-native").join("uploads"));
                candidates.push(home.join(".zuse").join("uploads"));
            }
        }
    }

    for candidate in candidates {
        if let Ok(canon) = tokio::fs::canonicalize(&candidate).await
            && !roots.iter().any(|existing| existing == &canon)
        {
            roots.push(canon);
        }
    }
    roots
}

/// Read `show_visual`'s asset files (paths confined to the agent's working
/// directory, enclosing git repo, temp dir, or Zuse uploads), base64-encoded
/// by name for the engine.
async fn read_visual_assets(
    assets: &std::collections::BTreeMap<String, String>,
) -> anyhow::Result<serde_json::Map<String, Value>> {
    let cwd = std::env::current_dir().context("cannot determine working directory for assets")?;
    read_visual_assets_in(assets, &cwd).await
}

async fn read_visual_assets_in(
    assets: &std::collections::BTreeMap<String, String>,
    allowed_root: &std::path::Path,
) -> anyhow::Result<serde_json::Map<String, Value>> {
    if assets.is_empty() {
        return Ok(serde_json::Map::new());
    }
    let canonical_root = tokio::fs::canonicalize(allowed_root)
        .await
        .context("cannot resolve working directory for assets")?;
    let allowed_roots = visual_asset_allowed_roots(&canonical_root).await;
    read_visual_assets_with_roots(assets, &canonical_root, &allowed_roots).await
}

async fn read_visual_assets_with_roots(
    assets: &std::collections::BTreeMap<String, String>,
    base_dir: &std::path::Path,
    allowed_roots: &[std::path::PathBuf],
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
    if assets.is_empty() {
        return Ok(serde_json::Map::new());
    }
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
        let candidate = base_dir.join(path);
        let canonical = tokio::fs::canonicalize(&candidate)
            .await
            .with_context(|| format!("asset '{name}': can't read {path}"))?;
        anyhow::ensure!(
            allowed_roots.iter().any(|root| canonical.starts_with(root)),
            "asset '{name}': path must reside within an allowed directory"
        );
        // Check metadata before opening so a FIFO/named pipe cannot block open().
        let metadata = tokio::fs::metadata(&canonical)
            .await
            .with_context(|| format!("asset '{name}': can't read {path}"))?;
        anyhow::ensure!(metadata.is_file(), "asset '{name}': {path} is not a file");
        anyhow::ensure!(
            metadata.len() <= MAX_ASSET_BYTES as u64,
            "asset '{name}' is over {} MB",
            MAX_ASSET_BYTES / (1024 * 1024)
        );
        let file = tokio::fs::File::open(&canonical)
            .await
            .with_context(|| format!("asset '{name}': can't read {path}"))?;
        // Bounded however the file changes (or lies about its size).
        let mut bytes = Vec::new();
        {
            use tokio::io::AsyncReadExt as _;
            file.take(MAX_ASSET_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .await
                .with_context(|| format!("asset '{name}': can't read {path}"))?;
        }
        anyhow::ensure!(
            bytes.len() <= MAX_ASSET_BYTES,
            "asset '{name}' is over {} MB",
            MAX_ASSET_BYTES / (1024 * 1024)
        );
        anyhow::ensure!(
            is_allowed_visual_asset(&bytes),
            "asset '{name}' is not a supported visual format (PNG, JPEG, WebP, Radiance HDR, or glTF/GLB)"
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
    #[serde(default)]
    worktree: bool,
    #[serde(alias = "baseBranch")]
    base_branch: Option<String>,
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

/// `read_chat` on a worker thread running on its own cloud computer: its
/// visible messages (no reasoning or tool output), paged like a local chat.
fn read_cloud_thread(thread: Value, args: &ReadChatArgs) -> anyhow::Result<Value> {
    anyhow::ensure!(
        args.tool_part_id.is_none(),
        "this thread runs on its own cloud computer; its tool output is not readable here"
    );
    let messages = thread["messages"].as_array().cloned().unwrap_or_default();
    if let Some(message_id) = &args.message_id {
        let message = messages
            .iter()
            .find(|m| m["id"].as_str() == Some(message_id.as_str()))
            .context("message_id not found in this chat; browse read_chat for saved ids")?;
        let text = message["text"].as_str().unwrap_or_default();
        let mut page = content_page(
            text,
            args.content_offset,
            args.content_limit.unwrap_or(8000).clamp(4, 8000),
        )?;
        page["messageId"] = json!(message_id);
        return Ok(page);
    }
    let total = messages.len();
    let limit = args.limit.unwrap_or(40).clamp(1, 500);
    let end = total.saturating_sub(args.offset);
    let start = end.saturating_sub(limit);
    let window = &messages[start..end];
    if args.message_ids_only {
        let ids: Vec<_> = window.iter().map(|m| m["id"].clone()).collect();
        return bounded_content_reply(json!({"messageIds":ids,
            "olderRemaining":start,"newerSkipped":total-end,"total":total}));
    }
    Ok(json!({
        "chatId": thread["chatId"],
        "title": thread["title"],
        "cloudComputer": thread["cloudComputer"],
        "total": total,
        "returned": window.len(),
        "olderRemaining": start,
        "newerSkipped": total - end,
        "olderNotShown": thread["truncated"],
        "pendingInput": thread["pendingInput"],
        "messages": window,
    }))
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

    /// The user's Git settings for a chat's own agent. An engine that is slow
    /// or too old to say must not hold up the agent's start.
    pub(crate) async fn git_instructions(&self) -> Option<String> {
        self.zuse.origin().chat_id.as_ref()?;
        let read = self
            .zuse
            .call(zuse_protocol::methods::GET_GIT_DEFAULTS, json!({}));
        let value = tokio::time::timeout(Duration::from_secs(2), read)
            .await
            .ok()?
            .ok()?;
        let defaults: zuse_protocol::pull_request_settings::GitDefaults =
            serde_json::from_value(value).ok()?;
        Some(defaults.instructions())
    }

    pub(crate) fn cloud_computers(&self) -> bool {
        self.cloud_computers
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
        all.push(ToolDef {
            name: "intern_website",
            description: "Ask the user to fill a public HTTPS POST form privately in Zuse. Match real field names and HTML types or autocomplete purposes. The site supplies all purchase terms. Never supply values, prices, selectors or scripts. Submitted or uncertain does not mean completed. Never retry a purchase.",
            input_schema: json!({
                "type":"object", "additionalProperties":false,
                "required":["internId","purpose","url","kind"],
                "properties":{
                    "internId":{"type":"string"},
                    "purpose":{"type":"string","minLength":1,"maxLength":160},
                    "url":{"type":"string","description":"Exact public HTTPS form URL without a query or fragment"},
                    "kind":{"type":"string","enum":["login","fields","checkout"]},
                    "fields":{"type":"array","maxItems":12,"items":{
                        "type":"object","additionalProperties":false,"required":["name","type","label"],
                        "properties":{
                            "name":{"type":"string","description":"Exact HTML field name"},
                            "type":{"type":"string","description":"HTML input type or autocomplete purpose"},
                            "label":{"type":"string","maxLength":64}
                        }
                    }}
                }
            }),
        });
        all.push(ToolDef {
            name: "intern_automation",
            description: "Your own automations: prompts that wake you on a schedule or an event. list returns them with revisions and the last run. save creates one, on at once, or replaces one with id and expectedRevision, keeping it on or off as it was; tell the owner it is on and that they can turn it off on your page. If the result has cannotRun, it was saved off: tell the owner that reason. pause turns one off, delete removes it, run starts an enabled one now, runs lists recent runs.",
            input_schema: json!({
                "type":"object", "additionalProperties":false,
                "required":["internId","action"],
                "properties":{
                    "internId":{"type":"string"},
                    "action":{"type":"string","enum":["list","save","pause","delete","run","runs"]},
                    "id":{"type":"string"},
                    "expectedRevision":{"type":"integer","minimum":1,"description":"The revision you read. Required to save over or pause an existing one."},
                    "requestId":{"type":"string","maxLength":200,"description":"For run: reuse it when retrying the same request."},
                    "automation":{
                        "type":"object","additionalProperties":false,
                        "required":["name","prompt","triggers"],
                        "properties":{
                            "name":{"type":"string","maxLength":200},
                            "description":{"type":"string"},
                            "prompt":{"type":"string","description":"What you will be asked to do each time."},
                            "triggers":{"type":"array","minItems":1,"items":{"type":"object"},"description":"{\"_tag\":\"schedule\",\"cron\":\"0 9 * * MON-FRI\",\"timezone\":\"Europe/London\"}. On a cloud computer also {\"_tag\":\"slack\",\"events\":[\"message\"],\"channelIds\":[\"C…\"],\"keywords\":[],\"includeBotMessages\":false}, {\"_tag\":\"github\",\"events\":[\"pull_request\"],\"repositories\":[\"owner/repo\"],\"actions\":[\"opened\"]} and {\"_tag\":\"webhook\"}."},
                            "onlyWhenNew":{"type":"boolean","description":"Schedules only: skip the run, at no cost, unless your Slack channel has new messages or an open issue changed."}
                        }
                    }
                }
            }),
        });
        all.push(ToolDef {
            name: "intern_slack",
            description: "Read and post in Slack. channels lists your linked channels plus other channels the bot can read. read lists recent messages (omit channel to read all linked channels, or pass a channel id to read any channel the bot is in; since in ms leaves out older conversations). thread reads one conversation by its first message's ts. post sends a message as you in a linked channel (pass channel when linked to multiple channels; pass thread to reply). To attach images or documents (for example a rendered card image) pass their absolute paths in files: up to 10 png, jpg, gif, webp, pdf, txt, md, csv, json, log, docx, xlsx or pptx files of at most 25 MB each, uploaded from this computer straight to Slack. If Slack can't take the files the text still posts and says so. Answers to a Slack request are posted for you. In a turn no person started you can post once, and after 3 unanswered posts in a channel posting pauses there until someone replies or mentions you.",
            input_schema: json!({
                "type":"object", "additionalProperties":false,
                "required":["internId","action"],
                "properties":{
                    "internId":{"type":"string"},
                    "action":{"type":"string","enum":["channels","read","thread","post"]},
                    "channel":{"type":"string","description":"Channel id (or name). Required for post when linked to multiple channels; optional for read/thread."},
                    "since":{"type":"integer"},
                    "thread":{"type":"string","description":"A message's ts."},
                    "text":{"type":"string","maxLength":12000},
                    "files":{"type":"array","maxItems":10,"items":{"type":"string"},"description":"Absolute paths of files to attach to a post."}
                }
            }),
        });
        all.push(ToolDef {
            name: "intern_discord",
            description: "Read and post in Discord across your connected server(s). channels lists available text channels. read lists recent messages (omit channel to check recent activity across connected channels, or pass a channel id; since in ms leaves out older messages). post sends a message in channel (or thread id when replying in a thread). Answers to a Discord request are posted for you. In a turn no person started you can post once, and after 3 unanswered posts in a channel posting pauses there until someone replies or mentions you.",
            input_schema: json!({
                "type":"object", "additionalProperties":false,
                "required":["internId","action"],
                "properties":{
                    "internId":{"type":"string"},
                    "action":{"type":"string","enum":["channels","read","post"]},
                    "channel":{"type":"string","description":"Discord channel id (or name). Required for post; optional for read."},
                    "since":{"type":"integer"},
                    "thread":{"type":"string","description":"Discord thread channel id to reply inside."},
                    "text":{"type":"string","maxLength":1900}
                }
            }),
        });
        all.push(ToolDef {
            name: "team_memory",
            description: "Shared team memory across all Interns in this workspace. Use this (not intern_files) when a fact, architecture detail, convention, deploy rule, customer context, or decision should be known by the whole team rather than just your own area. Keep TEAM.md as a short index (auto-loaded into every Intern's turns), detailed topics under knowledge/<topic>.md, and team decisions under decisions/<key>.md. Never store secrets or private personal preferences here. Pass expectedVersion (0 for new files, or the current version from read/list) on write; re-read and merge on version conflict. Use action=seed to idempotently seed TEAM.md from repository guidance files (AGENTS.md, CLAUDE.md, .cursorrules, README.md).",
            input_schema: json!({
                "type":"object", "additionalProperties":false,
                "required":["action"],
                "properties":{
                    "action":{"type":"string","enum":["list","read","search","write","history","seed"]},
                    "path":{"type":"string","description":"Relative path such as TEAM.md, knowledge/deploy.md, or decisions/use-pnpm.md."},
                    "query":{"type":"string","description":"Search terms for action=search."},
                    "content":{"type":"string","description":"Full file text for action=write."},
                    "expectedVersion":{"type":"integer","minimum":0,"description":"0 for a new file, or the current version from list/read."},
                    "version":{"type":"integer","minimum":1,"description":"Optional historical version for action=read."},
                    "commandId":{"type":"string","description":"Optional idempotency id for action=write or action=seed."},
                    "spaceId":{"type":"string","description":"Optional registered repository spaceId for action=seed (defaults to the first registered repository on this device)."},
                    "overwrite":{"type":"boolean","description":"For action=seed: replace existing TEAM.md instead of appending only unseeded sections (default false)."}
                }
            }),
        });
        for (name, description) in [
            ("intern_command", intern_command_description()),
            (
                "intern_files",
                "Use query for ranked memory, decisions and skills. Read this Intern's versioned files (rules, notes, digest, reports) with their current versions. Supply internId and optional history, or internId and path to read one file, including the read-only guides under guide/.",
            ),
            (
                "intern_events",
                "Read thread reports and blockers still waiting for intern_acknowledge. Supply internId; add history: true to also list events already acknowledged.",
            ),
            (
                "intern_issue",
                "Read one issue in full, including its whole description and older activity: supply internId and issueId (or its code, such as ZAP-3). Supply only internId for a compact list of open issues (code, id, title, status, owner, newest thread, pull request count, last update) with threads and open decisions; add closed: true to list closed issues too, or full: true for the whole board with each open issue's recent activity.",
            ),
            (
                "intern_digest",
                "Build a concise handoff digest for an Intern summarizing recently shipped issues, in-review PRs, recent completed runs, and shared team memory updates. Supply internId and optional limit (1-25, default 5).",
            ),
            (
                "intern_acknowledge",
                "Acknowledge handled thread reports. Supply internId and eventIds; unresolved human decisions remain separate.",
            ),
        ] {
            all.push(ToolDef {
                name,
                description,
                input_schema: if name=="intern_command" {intern_command_schema()}else if name=="intern_issue" {json!({"type":"object","properties":{"internId":{"type":"string"},"issueId":{"type":"string"},"closed":{"type":"boolean","description":"Without issueId: list closed issues too."},"full":{"type":"boolean","description":"Without issueId: the whole board, every issue with its recent activity, instead of the compact list."}},"required":["internId"]})}else if name=="intern_digest" {json!({"type":"object","properties":{"internId":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":25,"description":"Maximum items per section (default 5)."}},"required":["internId"]})}else if name=="intern_events" {json!({"type":"object","properties":{"internId":{"type":"string"},"history":{"type":"boolean","description":"Also list events already acknowledged."}},"required":["internId"]})}else{json!({"type":"object","properties":{"internId":{"type":"string"},"history":{"type":"boolean"},"path":{"type":"string"},"query":{"type":"string"},"peer":{"type":"string"},"eventIds":{"type":"array","items":{"type":"string"}}},"required":["internId"]})},
            });
        }
        if self.cloud_computers && in_chat {
            all.extend(crate::publications::definitions());
        }
        all.extend(crate::pull_requests::definitions());
        all.push(crate::phone_widgets::definition());
        all.extend(crate::machine_setup::definitions());
        let machine_setup = in_chat && self.machine_setup;
        all.into_iter()
            .filter(|tool| {
                if self.zuse.is_external()
                    && !EXTERNAL_READ_TOOLS.contains(&tool.name)
                    && !EXTERNAL_WRITE_TOOLS.contains(&tool.name)
                {
                    return false;
                }
                if crate::machine_setup::NAMES.contains(&tool.name) {
                    return machine_setup && !self.zuse.is_coordinator();
                }
                if !self.cloud_computers
                    && matches!(
                        tool.name,
                        "list_attached_computers"
                            | "run_on_computer"
                            | "list_computer_tasks"
                            | "run_computer_task"
                            | "computer_task_results"
                    )
                {
                    return false;
                }
                (in_chat
                    || (tool.name != "request_secret"
                        && tool.name != SHOW_VISUAL
                        && tool.name != SHOW_UI
                        && tool.name != crate::phone_widgets::NAME
                        && !tool.name.starts_with("plugins_")
                        && !tool.name.starts_with("device_")))
                    && (!self.zuse.is_coordinator() || coordinator_tool(tool.name))
                    && (!intern_tool(tool.name)
                        || self.zuse.is_coordinator()
                        || (self.zuse.is_intern_worker() && tool.name == "intern_command"))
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
        if self.zuse.is_external() && !self.has(name) {
            return Err("Tool is unavailable to this external connection".into());
        }
        if self.zuse.is_coordinator() && !coordinator_tool(name) {
            return Err(
                "an Intern delegates repository work to threads; use intern_command".into(),
            );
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
            crate::publications::LIST_PREVIEWS
            | crate::publications::CONFIGURE_PREVIEW
            | crate::publications::PUBLISH
            | crate::publications::LIST
            | crate::publications::UNPUBLISH
            | crate::publications::SET_VISIBILITY => {
                if !self.has(name) {
                    return Err("Preview and publishing tools require a cloud chat".into());
                }
                crate::publications::call(&self.zuse, name, args).await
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
            "intern_website" => {
                if !self.zuse.is_coordinator() || !self.has(name) {
                    return Err("Private forms require an Intern coordinator".into());
                }
                self.zuse
                    .control(zuse_protocol::control::INTERN_WEBSITE, args)
                    .await
            }
            "intern_command" => self.intern_command(args).await,
            "intern_files" => {
                self.zuse
                    .control(zuse_protocol::control::INTERN_FILES, args)
                    .await
            }
            "intern_events" => {
                let (args, history) = events_request(args);
                self.zuse
                    .control(zuse_protocol::control::INTERN_EVENTS, args)
                    .await
                    .map(|events| zuse_protocol::interns::pending_events(events, history))
            }
            "intern_issue" => {
                let (args, list) = issue_request(args);
                self.zuse
                    .control(zuse_protocol::control::INTERN_ISSUE, args)
                    .await
                    .map(|reply| issue_reply(reply, list))
            }
            "intern_digest" => {
                self.zuse
                    .control(zuse_protocol::control::INTERN_DIGEST, args)
                    .await
            }
            "intern_acknowledge" => {
                self.zuse
                    .control(zuse_protocol::control::ACK_INTERN_EVENTS, args)
                    .await
            }
            "intern_automation" => {
                self.zuse
                    .control(
                        zuse_protocol::control::INTERN_AUTOMATIONS,
                        automation_request(args),
                    )
                    .await
            }
            "intern_slack" => {
                self.zuse
                    .control(zuse_protocol::control::INTERN_SLACK, args)
                    .await
            }
            "intern_discord" => {
                self.zuse
                    .control(zuse_protocol::control::INTERN_DISCORD, args)
                    .await
            }
            "team_memory" => {
                self.zuse
                    .control(zuse_protocol::control::TEAM_MEMORY, args)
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
            "plugins_list" | "plugins_search" | "plugins_schema" | "plugins_call"
            | "plugins_create" => self.plugin_tool(name, args).await,
            "device_list" | "device_open" | "device_close" | "device_screenshot"
            | "device_input" | "device_install" => self.device_tool(name, args).await,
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
            crate::phone_widgets::NAME => crate::phone_widgets::call(&self.zuse, args).await,
            other if crate::pull_requests::NAMES.contains(&other) => {
                crate::pull_requests::call(&self.zuse, other, args).await
            }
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
        let created = match call(request).await {
            Ok(created) => created,
            // Nothing could take it: in a shared chat, say whose computer
            // it needs (the sender's), from their computers' list.
            Err(error) if format!("{error:#}").starts_with(computer_wait::NOT_CONNECTED) => {
                let owner = call(json!({"action":"computers"}))
                    .await
                    .ok()
                    .and_then(|computers| computer_wait::owner_of(&computers));
                return Err(computer_wait::explain_for(error, owner.as_deref()));
            }
            Err(error) => return Err(error),
        };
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
                let owner = computer_wait::owner_of(&created);
                Ok(
                    json!({"computers":created,"note":computer_wait::not_connected(owner.as_deref())}),
                )
            }
            _ => Ok(created),
        }
    }

    /// Agents get a compact result (new revision, the changed entity and a
    /// one-line summary); `fullState: true` returns the whole Intern as before.
    async fn intern_command(&self, mut args: Value) -> anyhow::Result<Value> {
        let full_state = args
            .as_object_mut()
            .and_then(|o| o.remove("fullState"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let result = self
            .zuse
            .control(zuse_protocol::control::INTERN_COMMAND, args.clone())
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
                "configExample":a::AutomationConfig {project_id:space.id,name:"Daily review".into(),description:String::new(),enabled:false,triggers:vec![a::AutomationTrigger::Schedule {cron:"0 9 * * MON-FRI".into(),timezone:"UTC".into(),once_at:None}],action:a::AutomationAction::CodeScan,session_id:None,intern_id:None,worktree:false,reuse_session:false,prompt:"Review recent commits for bugs. Report findings without changing files.".into(),agent,queue:Default::default(),rate_limit:Default::default(),notifications:vec![],cloud_machine:None,only_when_new:false}}),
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
            "plugins_create" => {
                json!({"action":"createAdapter","name":text("name")?,"adapter":args.get("adapter").filter(|a| a.is_object()).ok_or_else(||anyhow::anyhow!("adapter must be an object."))?})
            }
            "plugins_list" => json!({"action":"list"}),
            "plugins_search" => json!({"action":"search","query":text("query")?}),
            "plugins_schema" => json!({"action":"schema","address":text("address")?}),
            "plugins_call" => {
                json!({"action":"call","address":text("address")?,"arguments":args["arguments"].as_object().ok_or_else(||anyhow::anyhow!("arguments must be an object."))?})
            }
            _ => anyhow::bail!("Unknown plugin tool."),
        };
        let params = json!({"chatId":chat_id,"request":request});
        if name == "plugins_create" {
            let created = self
                .zuse
                .call_once(zuse_rpc::methods::PLUGIN_TOOLS, params)
                .await?;
            if created["state"] == "validationFailed" {
                return Ok(created);
            }
            let plugin = created["pluginId"]
                .as_str()
                .context("Missing generated plugin id")?;
            let summary = created["summary"]
                .as_str()
                .unwrap_or("Request fixtures passed. Review the tools before connecting. Workspace access requires sharing.");
            self.plugins_connect(PluginsConnectArgs {
                plugin: plugin.into(),
                reason: Some(summary.chars().take(300).collect()),
                reconnect: false,
            })
            .await?;
            Ok(created)
        } else if name == "plugins_call" {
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

    /// What an Intern's threads can run on now. On a cloud computer they get
    /// computers of their own, so the server answers for the account's
    /// sign-ins and credits; this computer's agents say nothing about them.
    /// `None` when threads run on this device, or the server is older.
    async fn thread_models(
        &self,
    ) -> anyhow::Result<Option<zuse_protocol::thread_launch::ThreadModels>> {
        if !self.cloud_computers || !self.zuse.is_coordinator() {
            return Ok(None);
        }
        let context = self
            .zuse
            .orchestration(zuse_protocol::cloud_orchestration::Request {
                workspace_id: String::new(),
                action: zuse_protocol::cloud_orchestration::Action::Context,
            })
            .await?;
        Ok(serde_json::from_value(context["threadModels"].clone())?)
    }

    async fn list_harnesses(&self, args: DeviceArgs) -> anyhow::Result<Value> {
        if let Some(usable) = self.thread_models().await? {
            return Ok(json!({
                "note": unread_note(&usable),
                "harnesses": usable.catalog.providers.iter().map(|agent| json!({
                    "id": agent.id,
                    "name": agent.name,
                    "available": true,
                })).collect::<Vec<_>>()
            }));
        }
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
        let usable = self.thread_models().await?;
        let note = usable.as_ref().and_then(unread_note);
        let models = match usable {
            Some(usable) => usable
                .catalog
                .providers
                .iter()
                .find(|agent| agent.id == harness)
                .map(|agent| agent.models.clone())
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "no thread can run on {} now. Usable: {}",
                        args.harness,
                        zuse_protocol::thread_launch::usable_now(&usable.catalog)
                    )
                })?,
            None => {
                let device = match args.device.as_deref() {
                    Some(key) => Some(self.zuse.resolve_device_id(Some(key)).await?),
                    None => None,
                };
                self.zuse.models_on(harness, device.as_deref()).await?
            }
        };
        Ok(json!({
            "harness": harness,
            "note": note,
            "models": models.iter().map(|m| json!({
                "id": m.id,
                "label": m.label,
                "description": m.description,
                "reasoningLevels": m.reasoning_levels,
                "options": m.options,
                "usesCredits": zuse_protocol::cloud_launch::is_credit_model(&m.id) && !m.unlimited,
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
        if let Some(mut thread) = self.cloud_thread(&args.chat).await? {
            let messages = thread["messages"].as_array().cloned().unwrap_or_default();
            thread["messageCount"] = json!(messages.len());
            thread["lastMessage"] = messages.last().cloned().unwrap_or(Value::Null);
            if let Some(object) = thread.as_object_mut() {
                object.remove("messages");
            }
            return Ok(thread);
        }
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
        let asked: Option<SandboxLevel> = args
            .sandbox
            .as_deref()
            .map(|raw| parse_enum("sandbox", raw).map_err(anyhow::Error::msg))
            .transpose()?;
        // The creating chat's access, unless it asks for another. Falling back
        // to asking left every delegated chat waiting for approvals.
        let mut inherited = SandboxLevel::WorkspaceWrite;
        let mut creator = None;
        if let Some(origin) = self.zuse.origin().chat_id.as_deref() {
            let chat = self.zuse.resolve_chat(origin).await?;
            anyhow::ensure!(
                chat.parent_chat_id.is_none(),
                "Side chats cannot create chats. Ask your parent chat to create another side chat."
            );
            // Of the turn, not of the chat's settings: an automation can run
            // an earlier Full access chat with less.
            inherited = self.zuse.running_access().await;
            // A full access chat runs without approvals, so a chat that has
            // to ask cannot get around that by creating one.
            anyhow::ensure!(
                asked != Some(SandboxLevel::DangerFullAccess)
                    || inherited == SandboxLevel::DangerFullAccess,
                "Only a chat with full access can create one with danger-full-access. Use sandbox auto or workspace-write."
            );
            creator = Some(chat);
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
        let sandbox = asked.unwrap_or(inherited);
        // The account picked for the creating chat, or the new one runs on
        // the computer's own login. It is saved per computer and per agent.
        let model_options = creator
            .filter(|chat| chat.device_id == device_id)
            .and_then(|chat| chat.config)
            .filter(|config| config.harness == harness)
            .map(|mut config| {
                config
                    .model_options
                    .retain(|name, _| name == zuse_protocol::AGENT_ACCOUNT_OPTION);
                config.model_options
            })
            .unwrap_or_default();
        let config = ChatConfig {
            plan: args.plan,
            harness,
            model: args.model.clone(),
            reasoning,
            model_options,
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
            let worktree = if args.worktree {
                let repo_path = space
                    .as_ref()
                    .map(|s| s.path.clone())
                    .or_else(|| cwd.clone())
                    .ok_or_else(|| {
                        anyhow::anyhow!("worktree: true requires a git project or cwd")
                    })?;
                let base = args
                    .base_branch
                    .as_deref()
                    .map(str::trim)
                    .filter(|b| !b.is_empty())
                    .unwrap_or("HEAD")
                    .to_owned();
                Some(zuse_protocol::WorktreeSpec {
                    repo_path,
                    base,
                    space_id: space.as_ref().map(|s| s.id.clone()),
                })
            } else {
                None
            };
            let sent = self
                .deliver_with_worktree(
                    &chat,
                    space.as_ref(),
                    &harnesses,
                    None,
                    prompt,
                    "run",
                    worktree,
                )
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

    /// A coordinator's worker that runs on its own cloud computer, read
    /// through the engine's one thread resolver. `Ok(None)` when `key` names
    /// no such thread; a local chat then answers.
    async fn cloud_thread(&self, key: &str) -> anyhow::Result<Option<Value>> {
        if !self.zuse.is_coordinator() {
            return Ok(None);
        }
        let read = self
            .zuse
            .control(
                zuse_protocol::control::INTERN_THREAD,
                json!({ "chatId": key }),
            )
            .await;
        match read {
            Ok(Value::Null) => Ok(None),
            Ok(thread) => Ok(Some(thread)),
            // A chat here still answers when the thread can't be read.
            Err(error) => match self.zuse.resolve_chat(key).await {
                Ok(_) => Ok(None),
                Err(_) => Err(error),
            },
        }
    }

    async fn read_chat(&self, args: ReadChatArgs) -> anyhow::Result<Value> {
        if let Some(thread) = self.cloud_thread(&args.chat).await? {
            return read_cloud_thread(thread, &args);
        }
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
            "message": "Shown in the chat. Don't restate it; reply with only what it doesn't already say.",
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
            "message": "The connection card is shown in the chat and updates live. Don't describe it; the user finishes signing in there.",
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
                attachments: Vec::new(),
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
        self.deliver_with_worktree(chat, space, harnesses, session, text, mode, None)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn deliver_with_worktree(
        &self,
        chat: &Chat,
        space: Option<&Space>,
        harnesses: &[HarnessInfo],
        session: Option<&Session>,
        text: String,
        mode: &str,
        worktree: Option<zuse_protocol::WorktreeSpec>,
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
                let sandbox = config
                    .as_ref()
                    .map(|c| c.sandbox)
                    .unwrap_or(SandboxLevel::WorkspaceWrite);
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
                    sandbox,
                    // The chat's own access, as for a queued or steered
                    // message. Without it a full access chat starts asking,
                    // and keeps asking in the turns that join this run.
                    auto_approve: sandbox == SandboxLevel::DangerFullAccess,
                    resume: None,
                    attachments: Vec::new(),
                    worktree,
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
    #[test]
    fn a_intern_manages_its_own_automations_but_not_the_projects() {
        let zuse = crate::Zuse::new(
            "ws://127.0.0.1:1".into(),
            crate::Origin {
                chat_id: Some("coordinator".into()),
                device_id: Some("local".into()),
            },
        )
        .with_control_context(None, true);
        let tools = super::Tools::new(std::sync::Arc::new(zuse)).list();
        let has = |name: &str| tools.iter().any(|t| t.name == name);
        assert!(has("intern_automation") && has("intern_slack") && has("team_memory"));
        assert!(!has("automation_save"));

        // The shapes the tool describes are the ones the engine reads.
        use zuse_protocol::{automation::InternAutomationAction, slack::InternSlackAction};
        let read = |args| {
            serde_json::from_value::<InternAutomationAction>(super::automation_request(args))
                .unwrap()
        };
        assert!(matches!(
            read(
                serde_json::json!({"internId":"z","action":"pause","id":"a","expectedRevision":2})
            ),
            InternAutomationAction::SetEnabled { enabled: false, .. }
        ));
        read(serde_json::json!({"internId":"z","action":"run","id":"a","requestId":"r"}));
        read(
            serde_json::json!({"internId":"z","action":"save","automation":{"name":"n","prompt":"p","onlyWhenNew":true,"triggers":[
            {"_tag":"schedule","cron":"0 9 * * MON-FRI","timezone":"Europe/London"},
            {"_tag":"slack","events":["message"],"channelIds":["C1"],"keywords":[],"includeBotMessages":false},
            {"_tag":"github","events":["pull_request"],"repositories":["owner/repo"],"actions":["opened"]},
            {"_tag":"webhook"}]}}),
        );
        for args in [
            serde_json::json!({"internId":"z","action":"read","since":1}),
            serde_json::json!({"internId":"z","action":"thread","thread":"1.2"}),
            serde_json::json!({"internId":"z","action":"post","text":"hi"}),
            serde_json::json!({"internId":"z","action":"post","text":"hi","files":["/tmp/card.png"]}),
        ] {
            serde_json::from_value::<InternSlackAction>(args).unwrap();
        }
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
        assert!(tools.iter().any(|t| t.name == "intern_command"));
        assert!(!tools.iter().any(|t| matches!(
            t.name,
            "intern_events" | "intern_files" | "intern_acknowledge"
        )));
        assert!(tools.iter().any(|t| t.name == "list_projects"));
        assert_eq!(super::renamed("zot_command"), "intern_command"); // legacy name, remove after one release
        assert_eq!(super::renamed("intern_command"), "intern_command");
        assert_eq!(super::renamed("list_projects"), "list_projects");
    }

    use super::*;

    #[test]
    fn read_chat_on_a_cloud_thread_returns_its_transcript() {
        let thread = json!({
            "chatId": "intern-worker-1", "title": "Count crates",
            "cloudComputer": "workspace-child", "truncated": false,
            "pendingInput": null,
            "messages": [
                {"id": "user-1", "role": "user", "text": "Count the crates"},
                {"id": "assistant-1", "role": "assistant", "text": "There are 47 crates."},
            ],
        });
        let args = |value: Value| serde_json::from_value::<ReadChatArgs>(value).unwrap();
        let read =
            read_cloud_thread(thread.clone(), &args(json!({"chat": "intern-worker-1"}))).unwrap();
        assert_eq!(read["chatId"], "intern-worker-1");
        assert_eq!(read["total"], 2);
        assert_eq!(read["messages"][1]["text"], "There are 47 crates.");
        let ids = read_cloud_thread(
            thread.clone(),
            &args(json!({"chat": "intern-worker-1", "message_ids_only": true, "limit": 1})),
        )
        .unwrap();
        assert_eq!(ids["messageIds"], json!(["assistant-1"]));
        assert_eq!(ids["olderRemaining"], 1);
        let page = read_cloud_thread(
            thread.clone(),
            &args(
                json!({"chat": "intern-worker-1", "message_id": "assistant-1", "content_limit": 9}),
            ),
        )
        .unwrap();
        assert_eq!(page["content"], "There are");
        assert!(
            read_cloud_thread(
                thread,
                &args(json!({"chat": "intern-worker-1", "message_id": "assistant-1", "tool_part_id": "t"})),
            )
            .is_err()
        );
    }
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
        /// The access of the turn that runs, when it isn't its chat's own.
        running_access: Option<&'static str>,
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
                zuse_protocol::permission::LIST => {
                    let chat = self
                        .extra_chats
                        .iter()
                        .find(|chat| chat["id"] == params["chatId"]);
                    let access = match chat.map(|chat| &chat["config"]) {
                        Some(config) if config["plan"] == true => json!("workspace-write"),
                        Some(config) => config["sandbox"].clone(),
                        None => Value::Null,
                    };
                    RpcReply::Value(json!({
                        "project": "p", "rules": [], "activity": [],
                        "runningAccess": self.running_access.map_or(access, Value::from)
                    }))
                }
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

    /// An Intern on a cloud computer chooses among what its threads can run
    /// on, not among the agents its own computer happens to have.
    #[tokio::test]
    async fn a_cloud_intern_lists_what_its_threads_can_run_on() {
        struct Computer(bool);
        #[async_trait]
        impl RpcService for Computer {
            async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
                Ok(RpcReply::Value(match method {
                    zuse_protocol::cloud_orchestration::METHOD => {
                        assert_eq!(params["request"]["action"]["type"], "context");
                        if self.0 {
                            json!({"threadModels":{"providers":[{"id":"zuse","name":"Zuse","defaultModel":"","models":[
                                {"id":"managed/claude-opus-5.5","label":"Opus","reasoningLevels":["low"]}]}],"unread":["codex"]}})
                        } else {
                            json!({"catalog":{}})
                        }
                    }
                    methods::LIST_MODELS => json!([{"id":"computers-own","label":"Own"}]),
                    other => return Err(RpcError::Failed(format!("unexpected {other}"))),
                }))
            }
        }
        let tools = |server_lists: bool, cloud: bool| {
            Tools::new(Arc::new(
                Zuse::with_client(
                    memory_client(Arc::new(Computer(server_lists))),
                    Origin {
                        chat_id: Some("zapper-seo-0".into()),
                        device_id: None,
                    },
                )
                .with_control_context(Some("grant".into()), true),
            ))
            .with_cloud_computers(cloud)
        };
        let cloud = tools(true, true);
        let harnesses = cloud.call("list_harnesses", json!({})).await.unwrap();
        assert_eq!(harnesses["harnesses"][0]["id"], "zuse");
        let note = harnesses["note"].as_str().unwrap();
        assert!(
            note.contains("What codex offers could not be read"),
            "{note}"
        );
        let models = cloud
            .call("list_models", json!({"harness":"zuse"}))
            .await
            .unwrap();
        assert_eq!(models["models"][0]["id"], "managed/claude-opus-5.5");
        assert_eq!(models["models"][0]["usesCredits"], true);
        let error = cloud
            .call("list_models", json!({"harness":"codex"}))
            .await
            .unwrap_err();
        assert!(
            format!("{error:?}").contains("zuse: managed/claude-opus-5.5"),
            "{error:?}"
        );
        // A server that doesn't list them, and an Intern on a desktop, read
        // the device's own.
        for own in [tools(false, true), tools(true, false)] {
            let models = own
                .call("list_models", json!({"harness":"zuse"}))
                .await
                .unwrap();
            assert_eq!(models["models"][0]["id"], "computers-own");
        }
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
            ("set_output_visibility", methods::SET_OUTPUT_VISIBILITY),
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
        // The computer learns which chat (and so which Intern) asked.
        assert_eq!(capture.0.lock().unwrap()[1].1["chatId"], "chat");
        assert_eq!(capture.0.lock().unwrap()[4].1["chatId"], "chat");
        assert!(!outside.has("publish_output"));
        assert!(!outside.has("set_output_visibility"));
        assert!(outside.call("publish_output", json!({})).await.is_err());
        assert!(
            outside
                .call("set_output_visibility", json!({}))
                .await
                .is_err()
        );
        assert_eq!(capture.0.lock().unwrap().len(), 5);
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
        let coordinator = Tools::new(Arc::new(
            Zuse::with_client(
                memory_client(capture.clone()),
                Origin {
                    chat_id: Some("intern-chat".into()),
                    device_id: None,
                },
            )
            .with_control_context(None, true),
        ));
        for tool in [
            "plugins_list",
            "plugins_search",
            "plugins_schema",
            "plugins_call",
            "plugins_create",
            "plugins_connect",
        ] {
            assert!(coordinator.has(tool), "missing {tool}");
        }
        coordinator
            .call(
                "plugins_call",
                json!({"chatId":"other-chat","address":"logs/search","arguments":{}}),
            )
            .await
            .unwrap();
        assert_eq!(capture.0.lock().unwrap()[1]["chatId"], "intern-chat");
        let human = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture.clone()),
            Origin::default(),
        )));
        assert!(!human.has("plugins_call"));
        assert!(human.call("plugins_list", json!({})).await.is_err());
        assert_eq!(capture.0.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn generated_integrations_are_origin_bound_and_publish_a_connect_card() {
        #[derive(Default)]
        struct Capture(Mutex<Vec<(String, Value)>>);
        #[async_trait]
        impl RpcService for Capture {
            async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
                self.0.lock().unwrap().push((method.into(), params));
                Ok(RpcReply::Value(if method == methods::PLUGIN_TOOLS {
                    json!({"pluginId":"custom-tested","testsPassed":1,"connected":false})
                } else {
                    assert_eq!(method, methods::PUBLISH_UI_BLOCK);
                    json!({"id":"card"})
                }))
            }
        }
        let capture = Arc::new(Capture::default());
        let agent = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture.clone()),
            Origin {
                chat_id: Some("origin".into()),
                device_id: None,
            },
        )));
        assert!(agent.has("plugins_create"));
        let result = agent
            .call(
                "plugins_create",
                json!({"name":"Reports","adapter":{},"chatId":"other"}),
            )
            .await
            .unwrap();
        assert_eq!(result["connected"], false);
        let requests = capture.0.lock().unwrap().clone();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].1["chatId"], "origin");
        assert_eq!(requests[0].1["request"]["action"], "createAdapter");
        assert_eq!(requests[1].1["chatId"], "origin");
        assert!(
            requests[1].1["spec"]
                .as_str()
                .unwrap()
                .contains("custom-tested")
        );
        let human = Tools::new(Arc::new(Zuse::with_client(
            memory_client(capture.clone()),
            Origin::default(),
        )));
        assert!(!human.has("plugins_create"));
        assert!(
            human
                .call("plugins_create", json!({"name":"Reports","adapter":{}}))
                .await
                .is_err()
        );
        assert_eq!(capture.0.lock().unwrap().len(), 2);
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
        // Agent tooling never reopens a thread, and sends no transfers.
        assert_eq!(params["automated"], true);
        assert!(params.get("transfers").is_none());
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

    fn chat_with_access(id: &str, sandbox: &str, plan: bool) -> Value {
        json!({
            "id": id, "deviceId": "dev-local", "title": id,
            "archived": false, "spaceId": "space-1",
            "config": { "harness": "claude-code", "model": "opus", "reasoning": null,
                        "sandbox": sandbox, "plan": plan },
            "createdAt": "2026-09-03T00:00:00Z"
        })
    }

    /// A message from another chat runs on the target chat's own access. A
    /// full access chat used to start asking for every command.
    #[tokio::test]
    async fn a_sent_message_keeps_the_target_chats_access() {
        for (sandbox, auto_approve) in [
            ("workspace-write", false),
            ("auto", false),
            ("danger-full-access", true),
        ] {
            let world = Arc::new(World {
                extra_chats: vec![
                    chat_with_access("sender", "auto", false),
                    chat_with_access("target", sandbox, false),
                ],
                ..Default::default()
            });
            let tools = tools(
                world.clone(),
                Origin {
                    chat_id: Some("sender".into()),
                    device_id: None,
                },
            );
            tools
                .call("send_message", json!({ "chat": "target", "text": "done" }))
                .await
                .unwrap();
            let writes = world.writes.lock().unwrap();
            let request = &writes.last().unwrap().1["command"]["request"];
            assert_eq!(request["sandbox"], sandbox);
            assert_eq!(request["autoApprove"], auto_approve, "{sandbox}");
        }
    }

    #[tokio::test]
    async fn only_a_full_access_chat_creates_a_full_access_chat() {
        for (sandbox, plan, allowed) in [
            ("workspace-write", false, false),
            ("auto", false, false),
            ("danger-full-access", true, false),
            ("danger-full-access", false, true),
        ] {
            let world = Arc::new(World {
                extra_chats: vec![chat_with_access("creator", sandbox, plan)],
                ..Default::default()
            });
            let tools = tools(
                world.clone(),
                Origin {
                    chat_id: Some("creator".into()),
                    device_id: None,
                },
            );
            let created = tools
                .call(
                    "create_chat",
                    json!({ "project": "space-1", "sandbox": "danger-full-access", "prompt": "go" }),
                )
                .await;
            let writes = world.writes.lock().unwrap();
            if allowed {
                created.unwrap();
                let request = &writes.last().unwrap().1["command"]["request"];
                assert_eq!(request["autoApprove"], true);
            } else {
                assert!(
                    created
                        .unwrap_err()
                        .contains("Only a chat with full access")
                );
                assert!(writes.is_empty(), "{sandbox} plan={plan}");
            }
        }
    }

    /// An automation can continue a Full access chat with less access. The
    /// chat's setting still says Full access then.
    #[tokio::test]
    async fn a_turn_with_less_access_than_its_chat_cannot_create_full_access() {
        for asked in [None, Some("danger-full-access")] {
            let world = Arc::new(World {
                extra_chats: vec![chat_with_access("creator", "danger-full-access", false)],
                running_access: Some("workspace-write"),
                ..Default::default()
            });
            let created = tools(
                world.clone(),
                Origin {
                    chat_id: Some("creator".into()),
                    device_id: None,
                },
            )
            .call(
                "create_chat",
                json!({ "project": "space-1", "sandbox": asked, "prompt": "go" }),
            )
            .await;
            let writes = world.writes.lock().unwrap();
            if asked.is_some() {
                assert!(
                    created
                        .unwrap_err()
                        .contains("Only a chat with full access")
                );
                assert!(writes.is_empty());
            } else {
                created.unwrap();
                assert_eq!(writes[0].1["config"]["sandbox"], "workspace-write");
            }
        }
    }

    /// Delegated chats used to start on "ask", so every one of them waited
    /// for its owner.
    #[tokio::test]
    async fn a_created_chat_starts_with_its_creators_access() {
        for (creator, plan, asked, expected) in [
            ("danger-full-access", false, None, "danger-full-access"),
            ("auto", false, None, "auto"),
            ("workspace-write", false, None, "workspace-write"),
            ("danger-full-access", true, None, "workspace-write"),
            ("danger-full-access", false, Some("auto"), "auto"),
        ] {
            let world = Arc::new(World {
                extra_chats: vec![chat_with_access("creator", creator, plan)],
                ..Default::default()
            });
            let tools = tools(
                world.clone(),
                Origin {
                    chat_id: Some("creator".into()),
                    device_id: None,
                },
            );
            tools
                .call(
                    "create_chat",
                    json!({ "project": "space-1", "sandbox": asked, "prompt": "go" }),
                )
                .await
                .unwrap();
            let writes = world.writes.lock().unwrap();
            let request = &writes.last().unwrap().1["command"]["request"];
            assert_eq!(writes[0].1["config"]["sandbox"], expected);
            assert_eq!(request["sandbox"], expected);
            assert_eq!(request["autoApprove"], expected == "danger-full-access");
        }
    }

    /// Chats an agent created ran on the computer's own login, whatever
    /// account its owner had picked.
    #[tokio::test]
    async fn a_created_chat_uses_its_creators_account_on_the_same_computer_and_agent() {
        for (agent, project, harness, expected) in [
            (
                "claude-code",
                "space-1",
                "claude-code",
                json!({ "zuseAgentAccount": "work" }),
            ),
            ("claude-code", "space-1", "codex", json!({})),
            // On another computer.
            ("codex", "space-unique", "codex", json!({})),
        ] {
            let mut creator = chat_with_access("creator", "auto", false);
            creator["config"]["harness"] = json!(agent);
            creator["config"]["modelOptions"] =
                json!({ "zuseAgentAccount": "work", "fastMode": true });
            let world = Arc::new(World {
                extra_chats: vec![creator],
                proxy_default: true,
                ..Default::default()
            });
            let tools = tools(
                world.clone(),
                Origin {
                    chat_id: Some("creator".into()),
                    device_id: None,
                },
            );
            tools
                .call(
                    "create_chat",
                    json!({ "project": project, "harness": harness, "prompt": "go" }),
                )
                .await
                .unwrap();
            let writes = world.writes.lock().unwrap();
            let options = |config: &Value| {
                config
                    .get("modelOptions")
                    .cloned()
                    .unwrap_or_else(|| json!({}))
            };
            assert_eq!(
                options(&writes[0].1["config"]),
                expected,
                "{project} {harness}"
            );
            let request = &writes.last().unwrap().1["command"]["request"];
            assert_eq!(options(request), expected, "{project} {harness}");
        }
    }

    /// Older hosts read exactly these fields; a held message must not
    /// reopen a settled thread, and its queue id comes back to the caller.
    #[tokio::test]
    async fn queued_send_keeps_the_wire_older_hosts_read() {
        let world = Arc::new(World::default());
        let tools = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-beta-2".into()),
                device_id: Some("dev-local".into()),
            },
        );
        let sent = tools
            .call(
                "send_message",
                json!({ "chat": "alpha", "text": "after this turn", "mode": "queue" }),
            )
            .await
            .unwrap();
        assert_eq!(sent["sent"]["delivery"], "queue");
        assert_eq!(sent["sent"]["id"], "q-1");
        let writes = world.writes.lock().unwrap();
        let (method, params) = writes.last().expect("a queued message");
        assert_eq!(method, methods::QUEUE_MESSAGE);
        let text = params["text"].as_str().unwrap();
        assert!(text.ends_with("after this turn"), "{text}");
        assert_eq!(
            *params,
            json!({
                "chatId": "chat-alpha-1",
                "text": text,
                "holdForTurnEnd": true,
                "automated": true,
            })
        );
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

    #[tokio::test]
    async fn local_mode_prunes_cloud_computer_tools_and_trims_instructions() {
        let world = Arc::new(World::default());
        let local_tools = tools(world.clone(), Origin::default());
        let local_names: Vec<&'static str> =
            local_tools.list().into_iter().map(|t| t.name).collect();
        for hidden in [
            "list_attached_computers",
            "run_on_computer",
            "list_computer_tasks",
            "run_computer_task",
            "computer_task_results",
        ] {
            assert!(
                !local_names.contains(&hidden),
                "local mode should omit cloud-only tool {hidden}"
            );
        }
        let local_init = crate::jsonrpc::handle_request(
            &local_tools,
            json!(1),
            "initialize",
            json!({ "protocolVersion": "2025-03-26" }),
        )
        .await;
        let local_instr = local_init["result"]["instructions"].as_str().unwrap();
        assert!(!local_instr.contains("run_on_computer"));
        assert!(
            local_instr.len() < 900,
            "local instructions should stay concise, got {} bytes",
            local_instr.len()
        );

        let cloud_tools = local_tools.with_cloud_computers(true);
        let cloud_names: Vec<&'static str> =
            cloud_tools.list().into_iter().map(|t| t.name).collect();
        assert!(cloud_names.contains(&"run_on_computer"));
        let cloud_init = crate::jsonrpc::handle_request(
            &cloud_tools,
            json!(2),
            "initialize",
            json!({ "protocolVersion": "2025-03-26" }),
        )
        .await;
        assert!(
            cloud_init["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("run_on_computer")
        );
    }

    #[tokio::test]
    async fn create_chat_worktree_forwards_worktree_spec() {
        let world = Arc::new(World::default());
        let t = tools(world.clone(), Origin::default());
        let out = t
            .call(
                "create_chat",
                json!({
                    "project": "space-1",
                    "prompt": "implement feature in isolation",
                    "worktree": true,
                    "baseBranch": "main"
                }),
            )
            .await
            .unwrap();
        assert!(out["chatId"].as_str().is_some());
        let writes = world.writes.lock().unwrap();
        let (method, params) = writes
            .iter()
            .find(|(m, p)| m == methods::QUEUE_COMMAND && p["command"]["kind"] == "run")
            .expect("Run command written");
        assert_eq!(method, methods::QUEUE_COMMAND);
        let wt = &params["command"]["request"]["worktree"];
        assert_eq!(wt["base"], "main");
        assert_eq!(wt["repoPath"], "/repo/zuse");
    }

    #[tokio::test]
    async fn visual_assets_confine_paths_and_validate_magic_bytes() {
        let outer = std::env::temp_dir().join(format!(
            "zuse-visual-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let root = outer.join("workspace");
        std::fs::create_dir_all(&root).unwrap();

        // Valid PNG inside workspace
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(b"rest-of-png");
        std::fs::write(root.join("ok.png"), &png).unwrap();

        // Valid embedded glTF JSON inside workspace
        std::fs::write(
            root.join("ok.gltf"),
            br#"{"asset":{"version":"2.0"},"scenes":[]}"#,
        )
        .unwrap();

        // Disallowed text/secret file inside workspace
        std::fs::write(
            root.join("secret.png"),
            b"-----BEGIN OPENSSH PRIVATE KEY-----",
        )
        .unwrap();

        // Valid PNG outside workspace (for traversal & symlink escape tests)
        std::fs::write(outer.join("outside.png"), &png).unwrap();

        // Valid Radiance HDR inside workspace; #?RGBE is rejected
        std::fs::write(
            root.join("sky.hdr"),
            b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n",
        )
        .unwrap();
        std::fs::write(root.join("rgbe.hdr"), b"#?RGBE\nFORMAT=32-bit_rle_rgbe\n").unwrap();

        let canonical_root = std::fs::canonicalize(&root).unwrap();
        let strict_roots = [canonical_root.clone()];

        let ok = read_visual_assets_with_roots(
            &[
                ("ok.png".to_owned(), "ok.png".to_owned()),
                ("ok.gltf".to_owned(), "ok.gltf".to_owned()),
                ("sky.hdr".to_owned(), "sky.hdr".to_owned()),
            ]
            .into_iter()
            .collect(),
            &canonical_root,
            &strict_roots,
        )
        .await
        .unwrap();
        assert_eq!(ok.len(), 3);

        // Reject #?RGBE header (unsupported by `image`)
        let bad_rgbe = read_visual_assets_with_roots(
            &[("rgbe.hdr".to_owned(), "rgbe.hdr".to_owned())]
                .into_iter()
                .collect(),
            &canonical_root,
            &strict_roots,
        )
        .await
        .unwrap_err();
        assert!(format!("{bad_rgbe:#}").contains("not a supported visual format"));

        // Reject non-visual magic bytes
        let bad_magic = read_visual_assets_with_roots(
            &[("secret.png".to_owned(), "secret.png".to_owned())]
                .into_iter()
                .collect(),
            &canonical_root,
            &strict_roots,
        )
        .await
        .unwrap_err();
        assert!(format!("{bad_magic:#}").contains("not a supported visual format"));

        // Reject `..` path traversal outside allowed root
        let traversal = read_visual_assets_with_roots(
            &[("escape.png".to_owned(), "../outside.png".to_owned())]
                .into_iter()
                .collect(),
            &canonical_root,
            &strict_roots,
        )
        .await
        .unwrap_err();
        assert!(format!("{traversal:#}").contains("must reside within an allowed directory"));

        // Reject symlink escaping allowed root
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outer.join("outside.png"), root.join("link.png")).unwrap();
            let symlink_escape = read_visual_assets_with_roots(
                &[("link.png".to_owned(), "link.png".to_owned())]
                    .into_iter()
                    .collect(),
                &canonical_root,
                &strict_roots,
            )
            .await
            .unwrap_err();
            assert!(
                format!("{symlink_escape:#}").contains("must reside within an allowed directory")
            );
        }

        let _ = std::fs::remove_dir_all(&outer);
    }

    #[tokio::test]
    async fn visual_assets_in_allows_temp_dir_and_rejects_outside_paths() {
        let workdir = std::env::temp_dir().join(format!(
            "zuse-visual-workdir-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&workdir).unwrap();

        let tmp_asset = std::env::temp_dir().join(format!(
            "zuse-visual-tmp-{}.hdr",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::write(&tmp_asset, b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n").unwrap();

        let ok = read_visual_assets_in(
            &[(
                "sky.hdr".to_owned(),
                tmp_asset.to_string_lossy().into_owned(),
            )]
            .into_iter()
            .collect(),
            &workdir,
        )
        .await
        .unwrap();
        assert_eq!(ok.len(), 1);

        // A file outside workdir, temp_dir, and uploads (e.g. this crate's Cargo.toml) is rejected.
        let outside = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let rejected = read_visual_assets_in(
            &[(
                "outside.png".to_owned(),
                outside.to_string_lossy().into_owned(),
            )]
            .into_iter()
            .collect(),
            &workdir,
        )
        .await
        .unwrap_err();
        assert!(format!("{rejected:#}").contains("must reside within an allowed directory"));

        let _ = std::fs::remove_file(&tmp_asset);
        let _ = std::fs::remove_dir_all(&workdir);
    }
}
