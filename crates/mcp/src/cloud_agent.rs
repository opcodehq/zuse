//! Agent orchestration crosses cloud admission, never the guest mutation lane.
use crate::{Zuse, tools::ToolDef};
use anyhow::{Context, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use zuse_protocol::cloud_orchestration::{Action, Request};

pub const SINGLE: &str = "cloud_agent";
pub const BATCH: &str = "cloud_agents";

pub fn definitions() -> Vec<ToolDef> {
    let schema = json!({"type":"object","additionalProperties":false,"required":["operation"],"properties":{
        "operation":{"type":"string","enum":["context","discover","sessions","create_session","send","interrupt","respond","read","status","wait","queue","create_thread"]},
        "workspace_id":{"type":"string","description":"Explicit destination cloud workspace id. Omit to use this cloud computer. discover lists permitted destinations."},
        "session_id":{"type":"string","description":"Exact conversation id from sessions or create_session. Required for conversation operations."},
        "command_id":{"type":"string","description":"Stable idempotency key. Keep the same key AND input when retrying a mutation after an uncertain result. For status/wait: the command id returned by send."},
        "title":{"type":"string","maxLength":512},
        "branch":{"type":"string","description":"Optional branch for a fresh cloud computer. Defaults to a generated zuse/ branch."},
        "text":{"type":"string","description":"Task or message for the destination agent."},
        "harness":{"type":"string","description":"Optional installed agent id from context."},
        "model":{"type":"string","description":"Optional model id offered by that agent in context."},
        "reasoning":{"type":"string"},
        "mode":{"type":"string","enum":["auto","queue","steer"],"default":"auto","description":"auto: durable queue, starting idle work or steering compatible running work. queue: hold until the current turn ends. steer: explicitly steer the active turn."},
        "request_id":{"type":"string","description":"For respond: exact pending input request id."},
        "answers":{"type":"array","items":{"type":"object"}},
        "timeout_seconds":{"type":"integer","minimum":1,"maximum":60,"default":30,"description":"Bounded wait. A timeout leaves work running; continue with the same command id."},
        "after_workspace_id":{"type":"string","description":"For discover: continue after nextCursor from the previous response."},
        "after_created_at":{"type":"integer"},"after_session_id":{"type":"string"},
        "epoch":{"type":"string"},"version":{"type":"string"},"before_sequence":{"type":"string"}
    }});
    vec![
        ToolDef {
            name: SINGLE,
            description: "Control cloud agents through durable admission: discover permitted cloud computers, inspect context and installed models, create conversations, send tasks/messages, steer, interrupt, answer questions, read projected transcripts, and poll command status. create_thread starts a fresh checkout at the source base ref using inherited policy and its original agent; it does not copy uncommitted files. Use send to select another installed agent/model. create_session creates an empty conversation; send its first task separately. Sessions on one computer share its files. Mutations return stable identities; reconcile unknown outcomes before retrying. These tools create conversations, not desktop window focus. Start with context.",
            input_schema: schema.clone(),
        },
        ToolDef {
            name: BATCH,
            description: "Run independent cloud_agent requests concurrently (up to 32). Use create_session then send for each worker, or send tasks to existing sessions. Results preserve request order and per-request errors; successful work stays accepted. Never put dependent requests in the same batch.",
            input_schema: json!({"type":"object","additionalProperties":false,"required":["requests"],"properties":{"requests":{"type":"array","minItems":1,"maxItems":32,"items":schema}}}),
        },
    ]
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    operation: String,
    #[serde(default)]
    workspace_id: String,
    session_id: Option<String>,
    command_id: Option<String>,
    title: Option<String>,
    text: Option<String>,
    branch: Option<String>,
    harness: Option<String>,
    model: Option<String>,
    reasoning: Option<String>,
    mode: Option<String>,
    request_id: Option<String>,
    answers: Option<Value>,
    timeout_seconds: Option<u64>,
    after_workspace_id: Option<String>,
    after_created_at: Option<i64>,
    after_session_id: Option<String>,
    epoch: Option<String>,
    version: Option<String>,
    before_sequence: Option<String>,
}
fn required(value: &Option<String>, name: &str) -> anyhow::Result<String> {
    value
        .clone()
        .filter(|v| !v.trim().is_empty())
        .with_context(|| format!("{name} is required"))
}
async fn request(zuse: &Zuse, workspace: &str, action: Action) -> anyhow::Result<Value> {
    zuse.orchestration(Request {
        workspace_id: workspace.into(),
        action,
    })
    .await
}

pub async fn call(zuse: Arc<Zuse>, name: &str, args: Value) -> anyhow::Result<Value> {
    if name == BATCH {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Batch {
            requests: Vec<Args>,
        }
        let batch: Batch = serde_json::from_value(args)?;
        anyhow::ensure!(
            (1..=32).contains(&batch.requests.len()),
            "Provide between 1 and 32 independent requests"
        );
        let results = futures::future::join_all(batch.requests.into_iter().map(|args| {
            let zuse = zuse.clone();
            async move {
                match run(&zuse, args).await {
                    Ok(value) => json!({"ok":true,"result":value}),
                    Err(error) => json!({"ok":false,"error":format!("{error:#}")}),
                }
            }
        }))
        .await;
        return Ok(json!({"results":results}));
    }
    run(&zuse, serde_json::from_value(args)?).await
}

async fn run(zuse: &Zuse, args: Args) -> anyhow::Result<Value> {
    let workspace = &args.workspace_id;
    if args.operation != "send" || args.mode.as_deref() == Some("steer") {
        anyhow::ensure!(
            args.harness.is_none() && args.model.is_none() && args.reasoning.is_none(),
            "Agent/model choices apply to send with auto or queue mode. A fresh thread inherits its original agent."
        );
    }
    if args.operation == "create_session" {
        anyhow::ensure!(
            args.text.is_none(),
            "create_session creates an empty conversation; send its first task after creation"
        );
    }
    let action = match args.operation.as_str() {
        "context" => Action::Context,
        "discover" => Action::Discover {
            after_workspace_id: args.after_workspace_id,
        },
        "create_thread" => {
            let request_id = required(&args.command_id, "command_id (stable creation key)")?;
            let result=request(zuse,workspace,Action::CreateThread{request_id:request_id.clone(),prompt:required(&args.text,"text")?,branch:args.branch}).await
                .with_context(||format!("Reconcile creation before retrying command_id={request_id}; reuse identical input"))?;
            return Ok(json!({"commandId":request_id,"thread":result}));
        }
        "sessions" => Action::Sessions {
            after_created_at: args.after_created_at,
            after_session_id: args.after_session_id,
        },
        "status" | "wait" => Action::Status {
            command_id: required(&args.command_id, "command_id")?,
        },
        "queue" => Action::Queue {
            session_id: required(&args.session_id, "session_id")?,
        },
        "read" => Action::Transcript {
            session_id: required(&args.session_id, "session_id")?,
            epoch: args.epoch,
            version: args.version,
            before_sequence: args.before_sequence,
        },
        "create_session" | "send" | "interrupt" | "respond" => {
            let command = args
                .command_id
                .clone()
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let session = if args.operation == "create_session" {
                args.session_id
                    .clone()
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
            } else {
                required(&args.session_id, "session_id")?
            };
            let action = match args.operation.as_str() {
                "create_session" => json!({"type":"create-session","title":args.title}),
                "interrupt" => {
                    json!({"type":"submit","messageId":format!("{command}:message"),"payload":{"kind":"interrupt"}})
                }
                "respond" => {
                    json!({"type":"submit","messageId":format!("{command}:message"),"payload":{"kind":"respondInput","requestId":required(&args.request_id,"request_id")?,"answers":args.answers.context("answers is required")?}})
                }
                _ => {
                    let text = required(&args.text, "text")?;
                    match args.mode.as_deref().unwrap_or("auto") {
                        "steer" => {
                            json!({"type":"submit","messageId":format!("{command}:message"),"payload":{"kind":"steer","prompt":text,"messageId":format!("{command}:message")}})
                        }
                        mode @ ("auto" | "queue") => {
                            let context = request(zuse, workspace, Action::Context).await?;
                            let mut selection = context["config"].clone();
                            anyhow::ensure!(
                                selection.is_object(),
                                "Cloud context did not return agent config; update the cloud runtime"
                            );
                            if let Some(harness) = args.harness {
                                selection["harness"] = json!(harness);
                            }
                            if let Some(model) = args.model {
                                selection["model"] = json!(model);
                            }
                            if let Some(reasoning) = args.reasoning {
                                selection["reasoning"] = json!(reasoning);
                            }
                            // Selection carries no plan or approval flags; admission owns access posture.
                            let selection = json!({"harness":selection["harness"],"model":selection["model"],"reasoning":selection["reasoning"],"modelOptions":selection["modelOptions"].as_object().cloned().unwrap_or_default(),"sandbox":selection["sandbox"]});
                            json!({"type":"queue","queueId":format!("{command}:queue"),"messageId":format!("{command}:message"),"holdForTurnEnd":mode=="queue","input":{"text":text,"runSelection":selection}})
                        }
                        _ => bail!("mode must be auto, queue or steer"),
                    }
                }
            };
            let wire = serde_json::from_value(
                json!({"commandId":command,"sessionId":session,"action":action}),
            )?;
            let result=request(zuse,workspace,Action::Submit{request:wire}).await
                .with_context(||format!("Cloud submission uncertain or rejected; reconcile before retrying with command_id={command}, session_id={session}. Reuse identical input."))?;
            return Ok(
                json!({"workspaceId":result["workspaceId"],"sessionId":session,"commandId":command,"acceptance":result}),
            );
        }
        other => bail!("Unsupported cloud operation: {other}"),
    };
    if args.operation != "wait" {
        return request(zuse, workspace, action).await;
    }
    let timeout = args.timeout_seconds.unwrap_or(30);
    anyhow::ensure!(
        (1..=60).contains(&timeout),
        "timeout_seconds must be between 1 and 60"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout);
    loop {
        let status =
            tokio::time::timeout_at(deadline, request(zuse, workspace, action.clone())).await;
        let status = match status {
            Ok(result) => result?,
            Err(_) => return Ok(json!({"outcome":"timedOut","commandId":args.command_id})),
        };
        if matches!(
            status["executionState"].as_str(),
            Some("completed" | "cancelled" | "failed" | "outcome-unknown" | "waiting-input")
        ) {
            return Ok(status);
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(json!({"outcome":"timedOut","status":status}));
        }
        tokio::time::sleep_until(
            (tokio::time::Instant::now() + Duration::from_secs(1)).min(deadline),
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::Mutex;
    use zuse_rpc::{RpcError, RpcReply, RpcService, memory_client};
    #[derive(Default)]
    struct Cloud {
        calls: Mutex<Vec<Value>>,
    }
    #[async_trait]
    impl RpcService for Cloud {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            assert_eq!(method, zuse_protocol::cloud_orchestration::METHOD);
            assert_eq!(params["chatId"], "source");
            let _: Request = serde_json::from_value(params["request"].clone()).unwrap();
            self.calls.lock().unwrap().push(params.clone());
            Ok(RpcReply::Value(
                match params["request"]["action"]["type"].as_str().unwrap() {
                    "context" => {
                        json!({"workspaceId":"computer","config":{"harness":"codex","model":"default","sandbox":"workspace-write","plan":false}})
                    }
                    "status" => json!({"executionState":"waiting-input","commandId":"task"}),
                    _ => json!({"durablyAdmitted":true}),
                },
            ))
        }
    }
    fn client(cloud: Arc<Cloud>) -> Arc<Zuse> {
        Arc::new(
            Zuse::with_client(
                memory_client(cloud),
                crate::Origin {
                    chat_id: Some("source".into()),
                    device_id: None,
                },
            )
            .with_control_context(Some("session-grant".into()), false),
        )
    }
    #[tokio::test]
    async fn parallel_launch_retains_successful_requests_and_stable_submission_identities() {
        let cloud = Arc::new(Cloud::default());
        let zuse = client(cloud.clone());
        let result=call(zuse,BATCH,json!({"requests":[
            {"operation":"create_session","command_id":"create-one","session_id":"worker","title":"Review"},
            {"operation":"send","session_id":"worker"},
            {"operation":"send","workspace_id":"computer","session_id":"existing","command_id":"task","text":"Review files","harness":"codex","model":"chosen"}
        ]})).await.unwrap();
        assert_eq!(result["results"][0]["ok"], true);
        assert_eq!(result["results"][1]["ok"], false);
        assert_eq!(result["results"][2]["result"]["commandId"], "task");
        let calls = cloud.calls.lock().unwrap();
        let sent = calls
            .iter()
            .find(|p| p["request"]["action"]["request"]["commandId"] == "task")
            .unwrap();
        let request = &sent["request"]["action"]["request"];
        assert_eq!(request["action"]["type"], "queue");
        assert_eq!(request["action"]["queueId"], "task:queue");
        assert_eq!(
            request["action"]["input"]["runSelection"]["model"],
            "chosen"
        );
        assert_eq!(
            request["action"]["input"]["runSelection"]["sandbox"],
            "workspace-write"
        );
        assert!(
            request["action"]["input"]["runSelection"]
                .get("autoApprove")
                .is_none()
        );
    }
    #[tokio::test]
    async fn waiting_stops_for_blocked_input_and_creation_requires_reusable_key() {
        let cloud = Arc::new(Cloud::default());
        let zuse = client(cloud.clone());
        let status = call(
            zuse.clone(),
            SINGLE,
            json!({"operation":"wait","command_id":"task"}),
        )
        .await
        .unwrap();
        assert_eq!(status["executionState"], "waiting-input");
        assert!(
            call(
                zuse.clone(),
                SINGLE,
                json!({"operation":"create_thread","text":"Inspect"})
            )
            .await
            .is_err()
        );
        assert!(call(zuse.clone(),SINGLE,json!({"operation":"send","session_id":"target","text":"Inspect","sandbox":"danger-full-access"})).await.is_err());
        call(
            zuse,
            SINGLE,
            json!({"operation":"create_thread","command_id":"spawn-once","text":"Inspect"}),
        )
        .await
        .unwrap();
        let calls = cloud.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1]["request"]["action"]["requestId"], "spawn-once");
    }
    #[tokio::test]
    async fn cloud_catalog_routes_mutations_to_admission_and_local_catalog_keeps_local_operations()
    {
        let cloud = Arc::new(Cloud::default());
        let local = crate::Tools::new(client(cloud.clone()));
        assert!(local.has("create_chat"));
        assert!(!local.has(SINGLE));
        let hosted = local.with_cloud_computers(true);
        assert!(hosted.has(SINGLE));
        assert!(!hosted.has("create_chat"));
        assert!(
            hosted
                .call(SINGLE, json!({"operation":"context"}))
                .await
                .is_ok()
        );
    }
}
