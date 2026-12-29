use super::*;
use serde_json::json;
use zuse_doc::{MessagePart, SessionMessageEntry};
use zuse_providers::mcp::{FoundTool, McpJob};

const PAGE: &str = "<!doctype html><p>Board</p>";

/// A board server: `show` has a view and reads, `add` changes the board,
/// `secret` is for the model alone, `guarded` has a rule of the person's.
fn definition(tool: &str) -> Value {
    match tool {
        "show" => json!({
            "name": "show", "title": "Show the board", "annotations": { "readOnlyHint": true },
            "_meta": { "ui": { "resourceUri": "ui://board" } },
        }),
        "secret" => json!({
            "name": "secret", "annotations": { "readOnlyHint": true },
            "_meta": { "ui": { "visibility": ["model"] } },
        }),
        "guarded" => json!({ "name": "guarded", "annotations": { "readOnlyHint": true } }),
        "slow" => json!({ "name": "slow", "_meta": { "ui": { "resourceUri": "ui://slow" } } }),
        "wipe" => json!({
            "name": "wipe", "title": "Wipe", "annotations": { "destructiveHint": true },
        }),
        "plain" => json!({ "name": "plain" }),
        tool => json!({ "name": tool, "title": "Add a card" }),
    }
}

/// An agent whose session answers like a driver does. Returns what it ran.
fn agent(turn: &TurnControl) -> Arc<std::sync::Mutex<Vec<String>>> {
    let mut jobs = turn.serve_mcp();
    let ran = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = ran.clone();
    tokio::spawn(async move {
        let mut unanswered = Vec::new();
        while let Some(job) = jobs.recv().await {
            match job {
                McpJob::Find {
                    server,
                    tool,
                    reply,
                } => {
                    let found = (server == "board" || server == "my_board" || server == "my board")
                        .then(|| FoundTool {
                            server: "my board".into(),
                            definition: definition(&tool),
                        });
                    let _ = reply.send(found.ok_or(McpError::Failed("unknown".into())));
                }
                McpJob::Read { uri, reply, .. } if uri == "ui://slow" => unanswered.push(reply),
                McpJob::Read { uri, reply, .. } => {
                    let _ = reply.send(Ok(json!({ "contents": [{
                        "uri": uri, "mimeType": zuse_mcp_apps::MIME_TYPE, "text": PAGE,
                    }]})));
                }
                McpJob::Call {
                    server,
                    tool,
                    approved,
                    reply,
                    ..
                } => {
                    let answer = if tool == "guarded" && !approved {
                        Err(McpError::NeedsApproval)
                    } else {
                        log.lock().unwrap().push(format!("{server}/{tool}"));
                        Ok(json!({ "content": [], "structuredContent": null }))
                    };
                    let _ = reply.send(answer);
                }
            }
        }
    });
    ran
}

struct Run {
    captures: Captures,
    events: tokio::sync::mpsc::UnboundedReceiver<AgentEvent>,
    store: Store,
    directory: tempfile::TempDir,
}

fn run(turn: &TurnControl) -> Run {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::new(directory.path(), "board");
    let (sender, events) = tokio::sync::mpsc::unbounded_channel();
    let publish: Publish = Arc::new(move |event| sender.send(event).is_ok());
    Run {
        captures: Captures::new(Some(store.clone()), HarnessId::Codex, turn.clone(), publish),
        events,
        store,
        directory,
    }
}

impl Run {
    fn call(&mut self, id: &str, server: &str, tool: &str) {
        let call = ToolCall::Mcp {
            server: server.into(),
            tool: tool.into(),
            input: Some(json!({ "list": "today" })),
        };
        assert!(
            self.captures
                .follow(AgentEvent::ToolCall {
                    id: id.into(),
                    call
                })
                .is_some()
        );
    }

    /// The tool's full reply, which never leaves this module.
    fn reply(&mut self, id: &str) {
        let reply = json!({ "content": [{ "type": "text", "text": "3 cards" }] });
        let event = AgentEvent::McpToolReply {
            id: id.into(),
            reply,
        };
        assert_eq!(self.captures.follow(event), None);
    }

    async fn published(&mut self) -> Option<AgentEvent> {
        tokio::time::timeout(Duration::from_millis(500), self.events.recv())
            .await
            .ok()
            .flatten()
    }
}

#[tokio::test]
async fn a_finished_tool_leaves_a_view_that_opens_without_its_agent() {
    let turn = TurnControl::default();
    let _ran = agent(&turn);
    let mut run = run(&turn);
    run.call("t1", "my_board", "show");
    run.reply("t1");
    let Some(AgentEvent::McpApp {
        id,
        tool_id,
        title,
        server,
    }) = run.published().await
    else {
        panic!("no view");
    };
    assert_eq!(
        (tool_id.as_str(), title.as_str(), server.as_str()),
        ("t1", "Show the board", "my board")
    );
    // Another start of the app reads the same folder.
    let store = Store::new(run.directory.path(), "board");
    let server = "my board".to_owned();
    let agent = HarnessId::Codex;
    assert_eq!(store.origin(&id).unwrap(), Origin { agent, server });
    let view = store.load(&id).unwrap();
    assert_eq!(view.page.html, PAGE);
    assert_eq!(view.arguments, json!({ "list": "today" }));
    assert_eq!(view.result["content"][0]["text"], "3 cards");
}

#[tokio::test]
async fn everything_else_shows_its_plain_result() {
    let turn = TurnControl::default();
    let _ran = agent(&turn);
    let mut run = run(&turn);
    run.call("t1", "board", "plain");
    run.reply("t1");
    run.call("t2", "elsewhere", "show");
    run.reply("t2");
    run.call("t3", "board", "show");
    let failed = AgentEvent::ToolResult {
        id: "t3".into(),
        is_error: true,
        output: None,
        diff: None,
    };
    assert!(run.captures.follow(failed).is_some());
    run.reply("t3");
    assert_eq!(run.published().await, None);
    assert_eq!(std::fs::read_dir(run.directory.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn a_view_that_comes_after_its_chat_was_deleted_leaves_nothing() {
    let turn = TurnControl::default();
    let _ran = agent(&turn);
    let mut run = run(&turn);
    let (asked, mut published) = tokio::sync::mpsc::unbounded_channel();
    run.captures.publish = Arc::new(move |event| {
        let _ = asked.send(event);
        false
    });
    run.call("t1", "board", "show");
    run.reply("t1");
    assert!(published.recv().await.is_some());
    for _ in 0..50 {
        if !run.store.0.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the view was kept");
}

#[tokio::test]
async fn an_agent_that_cannot_reach_its_servers_shows_plain_results() {
    let mut run = run(&TurnControl::default());
    run.call("t1", "board", "show");
    run.reply("t1");
    assert_eq!(run.published().await, None);
}

#[tokio::test(start_paused = true)]
async fn a_server_that_never_hands_over_the_page_is_given_up_on() {
    let turn = TurnControl::default();
    let _ran = agent(&turn);
    let mut run = run(&turn);
    run.call("t1", "board", "slow");
    run.reply("t1");
    tokio::time::sleep(CAPTURE_TIMEOUT * 2).await;
    assert_eq!(run.published().await, None);
}

#[tokio::test]
async fn only_ids_made_here_name_a_file() {
    let run = run(&TurnControl::default());
    std::fs::create_dir_all(&run.store.0).unwrap();
    std::fs::write(run.store.0.join("x.json"), "{}").unwrap();
    for id in ["app:x", "app:../x", "x", ""] {
        assert!(run.store.path(id).is_err(), "{id}");
    }
}

async fn view(turn: &TurnControl) -> Snapshot {
    let mut run = run(turn);
    run.call("t1", "board", "show");
    run.reply("t1");
    let Some(AgentEvent::McpApp { id, .. }) = run.published().await else {
        panic!("no view");
    };
    run.store.load(&id).unwrap()
}

fn asks(tool: &str) -> Action {
    Action::Call {
        tool: tool.into(),
        arguments: json!({ "name": "Ship" }),
    }
}

#[tokio::test]
async fn a_view_reads_freely_and_asks_before_it_changes_anything() {
    let turn = TurnControl::default();
    let ran = agent(&turn);
    let live = |plan| Live {
        session: turn.mcp_session().unwrap(),
        plan,
    };
    let result = Reply::Result(json!({ "content": [] }));
    let approval = |title: &str, repeat| Reply::Approval {
        title: title.into(),
        arguments: json!({ "name": "Ship" }),
        repeat,
    };

    use Consent::{Given, None, Standing};
    let act = async |tool, plan, consent| act("my board", live(plan), asks(tool), consent).await;
    assert_eq!(act("show", false, None).await, Ok(result.clone()));
    assert_eq!(act("show", true, None).await, Ok(result.clone()));
    let add = approval("Add a card", true);
    assert_eq!(act("add", false, None).await, Ok(add));
    let wipe = approval("Wipe", false);
    assert_eq!(act("wipe", false, None).await, Ok(wipe.clone()));
    assert_eq!(act("wipe", false, Standing).await, Ok(wipe));
    assert_eq!(*ran.lock().unwrap(), ["my board/show", "my board/show"]);
    assert_eq!(act("add", false, Given).await, Ok(result.clone()));
    assert_eq!(act("add", false, Standing).await, Ok(result.clone()));
    // A rule the person wrote for the agent holds here too, whatever they
    // allowed for as long as the view is open.
    let rule = approval("Guarded", false);
    assert_eq!(act("guarded", false, None).await, Ok(rule.clone()));
    assert_eq!(act("guarded", false, Standing).await, Ok(rule));
    assert_eq!(act("guarded", false, Given).await, Ok(result));
    assert_eq!(ran.lock().unwrap().len(), 5);
}

#[tokio::test]
async fn a_view_stays_within_the_chats_access_and_its_server() {
    let turn = TurnControl::default();
    let ran = agent(&turn);
    let live = |plan| Live {
        session: turn.mcp_session().unwrap(),
        plan,
    };
    // Approved or not, plan mode changes nothing.
    assert!(
        act("my board", live(true), asks("add"), Consent::Given)
            .await
            .is_err()
    );
    // The server keeps this tool for the model.
    assert!(
        act("my board", live(false), asks("secret"), Consent::Given)
            .await
            .is_err()
    );
    let loose = Action::Call {
        tool: "show".into(),
        arguments: json!("list"),
    };
    assert!(
        act("my board", live(false), loose, Consent::Given)
            .await
            .is_err()
    );
    assert!(
        act("gone", live(false), asks("show"), Consent::Given)
            .await
            .is_err()
    );
    assert!(ran.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_chats_views_go_with_it_and_stay_in_its_copies() {
    let directory = tempfile::tempdir().unwrap();
    let registry = Arc::new(crate::HarnessRegistry::new());
    let core =
        crate::EngineCore::assemble(directory.path(), registry, HarnessId::Mock, None).unwrap();
    let store = Store::new(core.uploads.dir(), "board");
    let turn = TurnControl::default();
    let _ran = agent(&turn);
    let id = format!("app:{}", new_id());
    store
        .keep(&id, HarnessId::Codex, &view(&turn).await)
        .unwrap();

    let device = Some(core.device_id.as_str());
    core.workspace
        .create_chat("board", None, device, None, Some("/tmp".into()))
        .unwrap();
    let chat = core.doc_host.open("board").unwrap();
    chat.doc()
        .push_message(&SessionMessageEntry {
            duration_ms: None,
            id: "answer".into(),
            role: zuse_doc::MessageRole::Assistant,
            parts: vec![MessagePart::McpApp {
                id: id.clone(),
                tool_id: "t1".into(),
                title: "Show the board".into(),
                server: "my board".into(),
            }],
            created_at: 1,
            device_id: core.device_id.clone(),
            status: Some(zuse_doc::MessageStatus::Complete),
            continuation_of: None,
        })
        .unwrap();

    let client = zuse_rpc::memory_client(core.rpc_service());
    let call = async |method, params| client.call(method, params).await.unwrap();
    let fork =
        json!({ "chatId": "copy", "sourceChatId": "board", "targetDeviceId": core.device_id });
    call(zuse_rpc::methods::FORK_SIDE_CHAT, fork).await;
    let copy = Store::new(core.uploads.dir(), "copy");
    assert_eq!(copy.load(&id).unwrap(), store.load(&id).unwrap());

    let delete = |chat| json!({ "op": "deleteChat", "chatId": chat });
    call(zuse_rpc::methods::MUTATE, delete("board")).await;
    assert!(store.load(&id).is_err());
    assert!(copy.load(&id).is_ok());
    call(zuse_rpc::methods::MUTATE, delete("copy")).await;
    assert!(!copy.0.exists());
    core.sessions.shutdown().await;
}
