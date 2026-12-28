use super::*;
use serde_json::json;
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
    let store = Store::new(directory.path());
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
    let (agent, view) = Store::new(run.directory.path()).load(&id).await.unwrap();
    assert_eq!(agent, HarnessId::Codex);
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
    std::fs::write(run.directory.path().join("x-mcp-app.json"), "{}").unwrap();
    for id in ["app:x", "app:../x", "x", ""] {
        assert!(run.store.load(id).await.is_err(), "{id}");
    }
}

async fn view(turn: &TurnControl) -> Snapshot {
    let mut run = run(turn);
    run.call("t1", "board", "show");
    run.reply("t1");
    let Some(AgentEvent::McpApp { id, .. }) = run.published().await else {
        panic!("no view");
    };
    run.store.load(&id).await.unwrap().1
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
    let view = view(&turn).await;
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

    let act = async |tool, plan, approved| act(&view, live(plan), asks(tool), approved).await;
    assert_eq!(act("show", false, false).await, Ok(result.clone()));
    assert_eq!(act("show", true, false).await, Ok(result.clone()));
    assert_eq!(
        act("add", false, false).await,
        Ok(approval("Add a card", true))
    );
    assert_eq!(act("wipe", false, false).await, Ok(approval("Wipe", false)));
    assert_eq!(*ran.lock().unwrap(), ["my board/show", "my board/show"]);
    assert_eq!(act("add", false, true).await, Ok(result.clone()));
    // A rule the person wrote for the agent holds here too.
    assert_eq!(
        act("guarded", false, false).await,
        Ok(approval("guarded", false))
    );
    assert_eq!(act("guarded", false, true).await, Ok(result));
    assert_eq!(ran.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn a_view_stays_within_the_chats_access_and_its_server() {
    let turn = TurnControl::default();
    let ran = agent(&turn);
    let mut view = view(&turn).await;
    let live = |plan| Live {
        session: turn.mcp_session().unwrap(),
        plan,
    };
    // Approved or not, plan mode changes nothing.
    assert!(act(&view, live(true), asks("add"), true).await.is_err());
    // The server keeps this tool for the model.
    assert!(act(&view, live(false), asks("secret"), true).await.is_err());
    let loose = Action::Call {
        tool: "show".into(),
        arguments: json!("list"),
    };
    assert!(act(&view, live(false), loose, true).await.is_err());
    view.server = "gone".into();
    assert!(act(&view, live(false), asks("show"), true).await.is_err());
    assert!(ran.lock().unwrap().is_empty());
}
