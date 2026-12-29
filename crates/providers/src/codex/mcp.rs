//! Codex's MCP servers over the app-server. Its `mcpServer/tool/call` runs
//! without asking, so the rule the person set for a tool is read here first.
//! Verified live against codex-cli 0.179.0.
use crate::{
    HarnessError, TurnControl,
    jsonrpc::RpcClient,
    mcp::{FoundTool, McpError, McpJob},
};
use serde_json::{Value, json};

/// What `initialize` says this client can do. With the views extension,
/// servers offer their tools' views and Codex passes them on.
pub(super) fn client_capabilities() -> Value {
    json!({
        "experimentalApi": true,
        "extensions": {
            "io.modelcontextprotocol/ui": { "mimeTypes": ["text/html;profile=mcp-app"] },
        },
    })
}

/// Answers for the thread's servers until dropped.
pub(super) struct Serving(tokio::task::JoinHandle<()>);

impl Drop for Serving {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(super) fn serve(turn: &TurnControl, client: &RpcClient, thread: &str, cwd: &str) -> Serving {
    let mut jobs = turn.serve_mcp();
    let (client, thread, cwd) = (client.clone(), thread.to_owned(), cwd.to_owned());
    Serving(tokio::spawn(async move {
        let mut running = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                job = jobs.recv() => match job {
                    Some(job) => {
                        running.spawn(answer(client.clone(), thread.clone(), cwd.clone(), job));
                    }
                    None => return,
                },
                Some(_) = running.join_next() => {}
            }
        }
    }))
}

async fn answer(client: RpcClient, thread: String, cwd: String, job: McpJob) {
    let failed = |error: HarnessError| McpError::Failed(error.to_string());
    match job {
        McpJob::Find {
            server,
            tool,
            reply,
        } => {
            let listed = client
                .request(
                    "mcpServerStatus/list",
                    json!({ "threadId": thread, "serverName": server, "detail": "toolsAndAuthOnly" }),
                )
                .await
                .map_err(failed);
            let found = listed.and_then(|listed| {
                listed["data"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|status| status["name"] == server.as_str())
                    .map(|status| &status["tools"][tool.as_str()])
                    .filter(|definition| definition.is_object())
                    .map(|definition| {
                        let mut definition = definition.clone();
                        definition["name"] = Value::String(tool);
                        FoundTool { server, definition }
                    })
                    .ok_or_else(|| McpError::Failed("The tool is not available.".into()))
            });
            let _ = reply.send(found);
        }
        McpJob::Read { server, uri, reply } => {
            let read = client.request(
                "mcpServer/resource/read",
                json!({ "threadId": thread, "server": server, "uri": uri }),
            );
            let _ = reply.send(read.await.map_err(failed));
        }
        McpJob::Call {
            server,
            tool,
            arguments,
            approved,
            reply,
        } => {
            if !approved {
                let params = json!({ "includeLayers": false, "cwd": cwd });
                let asks = match client.request("config/read", params).await {
                    Ok(read) => asks_first(&read["config"], &server, &tool),
                    Err(_) => true,
                };
                if asks {
                    let _ = reply.send(Err(McpError::NeedsApproval));
                    return;
                }
            }
            let called = client.request(
                "mcpServer/tool/call",
                json!({ "threadId": thread, "server": server, "tool": tool, "arguments": arguments }),
            );
            let _ = reply.send(called.await.map_err(failed));
        }
    }
}

/// Whether the person's Codex settings want to be asked before this tool runs.
fn asks_first(config: &Value, server: &str, tool: &str) -> bool {
    let server = &config["mcp_servers"][server];
    server["tools"][tool]["approval_mode"]
        .as_str()
        .or_else(|| server["default_tools_approval_mode"].as_str())
        == Some("prompt")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tools_own_rule_comes_before_its_servers() {
        let config = json!({ "mcp_servers": {
            "my board": {
                "default_tools_approval_mode": "prompt",
                "tools": { "show": { "approval_mode": "approve" } },
            },
            "maps": { "tools": { "find": { "approval_mode": "prompt" } } },
        }});
        assert!(asks_first(&config, "my board", "add"));
        assert!(!asks_first(&config, "my board", "show"));
        assert!(asks_first(&config, "maps", "find"));
        assert!(!asks_first(&config, "maps", "zoom"));
        assert!(!asks_first(&config, "other", "zoom"));
        assert!(!asks_first(&json!({}), "maps", "find"));
    }
}
