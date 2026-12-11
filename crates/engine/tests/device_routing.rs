//! M4b integration: `targetDeviceId` routing — engine A forwards device-addressed RPCs
//! to engine B through B's device-room relay (host relay on B, link cache on A), with a
//! minimal in-memory device-room standing in for the edge DO (route client→host with
//! `from` stamped, host→client by `to`).

// tungstenite's `accept_hdr_async` callback signature fixes the Err type as a full
// `Response` — its size is not ours to shrink.
#![allow(clippy::result_large_err)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use futures::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{
    Request as WsRequest, Response as WsResponse,
};

use zuse_engine::{EngineCore, HarnessRegistry};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls};
use zuse_rpc::{
    DeviceFrameHeader, LinkCache, LinkCacheConfig, StaticToken, decode_device_frame,
    encode_device_frame, methods,
};

// ---------------------------------------------------------------------------
// Minimal in-memory device room (route-only subset of the DO semantics)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RelayState {
    host: Option<mpsc::UnboundedSender<Vec<u8>>>,
    clients: HashMap<String, mpsc::UnboundedSender<Vec<u8>>>,
}

async fn fake_device_room() -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind relay");
    let url = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().expect("addr").port()
    );
    let state = Arc::new(Mutex::new(RelayState::default()));
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let state = state.clone();
            tokio::spawn(async move {
                let mut uri = String::new();
                let Ok(ws) = tokio_tungstenite::accept_hdr_async(
                    stream,
                    |req: &WsRequest, res: WsResponse| {
                        uri = req.uri().to_string();
                        Ok(res)
                    },
                )
                .await
                else {
                    return;
                };
                let query = uri.split_once('?').map(|(_, q)| q).unwrap_or("");
                let is_host = query.contains("role=host");
                let conn_id = query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix("connId="))
                    .unwrap_or("anon")
                    .to_string();
                let (mut sink, mut ws_stream) = ws.split();
                let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
                {
                    let mut st = state.lock().expect("lock");
                    if is_host {
                        st.host = Some(tx);
                    } else {
                        st.clients.insert(conn_id.clone(), tx);
                    }
                }
                let writer = tokio::spawn(async move {
                    while let Some(bytes) = rx.recv().await {
                        if sink.send(WsMessage::Binary(bytes)).await.is_err() {
                            break;
                        }
                    }
                });
                while let Some(Ok(message)) = ws_stream.next().await {
                    let WsMessage::Binary(bytes) = message else {
                        continue;
                    };
                    let Ok((header, payload)) = decode_device_frame(&bytes) else {
                        break;
                    };
                    let st = state.lock().expect("lock");
                    if is_host {
                        let Some(to) = header.to else { continue };
                        if let Some(client) = st.clients.get(&to) {
                            let stripped = DeviceFrameHeader::new(header.s, header.k);
                            let _ = client
                                .send(encode_device_frame(&stripped, &payload).expect("encode"));
                        }
                    } else if let Some(host) = &st.host {
                        let mut routed = DeviceFrameHeader::new(header.s, header.k);
                        routed.from = Some(conn_id.clone());
                        let _ = host.send(encode_device_frame(&routed, &payload).expect("encode"));
                    }
                }
                writer.abort();
            });
        }
    });
    (url, task)
}

// ---------------------------------------------------------------------------
// Engine fixtures
// ---------------------------------------------------------------------------

/// Instant mock harness so a forwarded QueueCommand fully executes on the target.
struct InstantHarness(HarnessId);

#[async_trait]
impl Harness for InstantHarness {
    fn id(&self) -> HarnessId {
        self.0
    }
    fn display_name(&self) -> &str {
        "Instant"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        _request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        Ok(futures::stream::iter([
            Ok(AgentEvent::SessionStarted {
                harness: self.0,
                model: "instant-1".into(),
                tools: vec![],
                cwd: "/tmp".into(),
                session_id: "hs-1".into(),
                assistant_message_id: "a-1".into(),
            }),
            Ok(AgentEvent::TextDelta {
                text: "remote reply".into(),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("hs-1".into()),
            }),
        ])
        .boxed())
    }
}

fn registry() -> Arc<HarnessRegistry> {
    registry_for(HarnessId::Mock)
}

fn registry_for(harness: HarnessId) -> Arc<HarnessRegistry> {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(InstantHarness(harness)));
    Arc::new(registry)
}

fn assemble(dir: &std::path::Path, device_id: &str) -> EngineCore {
    std::fs::create_dir_all(dir).expect("create data dir");
    std::fs::write(dir.join("device-id"), device_id).expect("write device id");
    EngineCore::assemble(dir, registry(), HarnessId::Mock, None).expect("engine assembles")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_entry_mutations_are_forwarded_to_the_owning_plain_folder() {
    let (relay_url, _relay) = fake_device_room().await;
    let dirs = tempfile::tempdir().unwrap();
    let host = assemble(&dirs.path().join("host"), "mutation-host");
    let _host_relay = host.start_host_relay(&relay_url);
    let viewer = assemble(&dirs.path().join("viewer"), "mutation-viewer");
    let mut config = LinkCacheConfig::new(relay_url, Arc::new(StaticToken("test-user".into())));
    config.probe_timeout = Duration::from_secs(5);
    viewer.set_links(LinkCache::new(config));
    let folder = dirs.path().join("plain-folder");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("original.txt"), "host only").unwrap();
    host.workspace
        .create_space(
            "mutation-space",
            "mutation-host",
            &folder.to_string_lossy(),
            None,
            false,
        )
        .unwrap();
    let client = zuse_rpc::memory_client(viewer.rpc_service());
    let page = client
        .call(
            methods::LIST_WORKSPACE_DIRECTORY,
            serde_json::json!({"spaceId":"mutation-space","targetDeviceId":"mutation-host"}),
        )
        .await
        .unwrap();
    let entry = &page["entries"][0];
    assert!(page["checkoutId"].as_str().unwrap().starts_with("folder-"));
    let moved=client.call(methods::MOVE_WORKSPACE_ENTRY,serde_json::json!({
        "spaceId":"mutation-space","targetDeviceId":"mutation-host","operationId":"remote-move",
        "expectedCheckoutId":page["checkoutId"],"sourcePath":"original.txt","destinationPath":"renamed.txt",
        "expectedSourceRevision":entry["mutationRevision"],"expectedKind":"file"
    })).await.unwrap();
    assert_eq!(moved["status"], "applied");
    assert_eq!(
        std::fs::read_to_string(folder.join("renamed.txt")).unwrap(),
        "host only"
    );
    let deleted=client.call(methods::DELETE_WORKSPACE_ENTRY,serde_json::json!({
        "spaceId":"mutation-space","targetDeviceId":"mutation-host","operationId":"remote-delete",
        "expectedCheckoutId":page["checkoutId"],"path":"renamed.txt",
        "expectedSourceRevision":moved["entry"]["mutationRevision"],"expectedKind":"file","recursive":false
    })).await.unwrap();
    assert_eq!(deleted["status"], "applied");
    assert!(!folder.join("renamed.txt").exists());
    viewer.shutdown().await;
    host.shutdown().await;
}

/// Records each run it is handed, then finishes like [`InstantHarness`].
/// Registered as an agent that is enabled once installed, as a real one would be.
struct RecordingHarness(Arc<Mutex<Vec<RunRequest>>>);

#[async_trait]
impl Harness for RecordingHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Codex
    }
    fn display_name(&self) -> &str {
        "Recording"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.0.lock().unwrap().push(request.clone());
        InstantHarness(HarnessId::Codex)
            .run(request, controls)
            .await
    }
}

const MCP_RESOURCE: &str = "http://localhost/mcp";
const MCP_REDIRECT: &str = "http://127.0.0.1:1234/callback";

async fn mcp_tool(
    client: &zuse_rpc::RpcClient,
    token: &str,
    name: &str,
    arguments: serde_json::Value,
) -> Result<serde_json::Value, zuse_rpc::RpcError> {
    let reply = client
        .call(
            "ExternalMcpRequest",
            serde_json::json!({"token":token,"resource":MCP_RESOURCE,"request":{
                "jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}
            }}),
        )
        .await?;
    Ok(reply["result"].clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_external_connection_runs_granted_work_on_another_computer_of_the_account() {
    use serde_json::json;
    let (relay_url, _relay) = fake_device_room().await;
    let dirs = tempfile::tempdir().unwrap();
    let runs = Arc::new(Mutex::new(Vec::new()));
    let host_dir = dirs.path().join("host");
    std::fs::create_dir_all(&host_dir).unwrap();
    std::fs::write(host_dir.join("device-id"), "mcp-host").unwrap();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(RecordingHarness(runs.clone())));
    let host = EngineCore::assemble(&host_dir, Arc::new(registry), HarnessId::Codex, None).unwrap();
    // Runs get Zuse's own tools only when the engine serves a port.
    host.sessions.set_ipc_port(1);
    let _host_relay = host.start_host_relay(&relay_url);
    let entry = assemble(&dirs.path().join("entry"), "mcp-entry");
    let mut config = LinkCacheConfig::new(relay_url, Arc::new(StaticToken("test-user".into())));
    config.probe_timeout = Duration::from_secs(5);
    entry.set_links(LinkCache::new(config));
    // What account sync gives the entry point: the other computer and its projects.
    entry.workspace.upsert_device_row(
        &serde_json::from_value(json!({"id":"mcp-host","name":"Studio","platform":"linux",
            "lastSeenAt":null,"capabilities":zuse_protocol::capabilities::current()}))
        .unwrap(),
    );
    for project in ["shared", "private"] {
        let folder = dirs.path().join(project);
        std::fs::create_dir(&folder).unwrap();
        for core in [&host, &entry] {
            core.workspace
                .create_space(
                    project,
                    "mcp-host",
                    &folder.to_string_lossy(),
                    Some(project.into()),
                    false,
                )
                .unwrap();
        }
    }

    let client = zuse_rpc::memory_client(entry.rpc_service());
    let choices = client
        .call("ManageMcpConnections", json!({"action":"choices"}))
        .await
        .unwrap();
    assert!(
        choices
            .as_array()
            .unwrap()
            .iter()
            .any(|computer| computer["id"] == "mcp-host" && computer["name"] == "Studio"),
        "{choices}"
    );
    let app = client
        .call(
            "ExternalMcpOAuth",
            json!({"action":"register","input":{"client_name":"Assistant","redirect_uris":[MCP_REDIRECT]}}),
        )
        .await
        .unwrap();
    let request = json!({"client_id":app["client_id"],"redirect_uri":MCP_REDIRECT,"resource":MCP_RESOURCE,
        "response_type":"code","code_challenge_method":"S256",
        "code_challenge":"7w_YNF9DSfIdPf_pRjSq646_kPr-2-o9NAl16JGghdM"});
    let code = client
        .call(
            "ManageMcpConnections",
            json!({"action":"authorize","request":request,"projects":["shared"],"execute":true}),
        )
        .await
        .unwrap();
    let issued = client
        .call(
            "ExternalMcpOAuth",
            json!({"action":"exchange","input":{"grant_type":"authorization_code","code":code["code"],
                "code_verifier":"v".repeat(43),"client_id":app["client_id"],
                "redirect_uri":MCP_REDIRECT,"resource":MCP_RESOURCE}}),
        )
        .await
        .unwrap();
    let token = issued["access_token"].as_str().unwrap();

    let projects = mcp_tool(&client, token, "list_projects", json!({}))
        .await
        .unwrap()
        .to_string();
    assert!(
        projects.contains("shared") && !projects.contains("private"),
        "{projects}"
    );
    let refused = mcp_tool(
        &client,
        token,
        "create_chat",
        json!({"project":"private","harness":"codex","prompt":"hello"}),
    )
    .await;
    assert!(refused.is_err() || refused.unwrap()["isError"] == true);
    // Stands in for account sync: the host's chats reach the entry computer's list.
    let mirror = {
        let (from, to) = (host.workspace.clone(), entry.workspace.clone());
        tokio::spawn(async move {
            let mut chats = from.watch_chats();
            loop {
                for chat in chats.borrow_and_update().clone() {
                    if to.chat(&chat.id).ok().flatten().is_none() {
                        let _ = to.create_chat(
                            &chat.id,
                            chat.space_id.as_deref(),
                            Some(&chat.device_id),
                            None,
                            None,
                        );
                    }
                }
                if chats.changed().await.is_err() {
                    return;
                }
            }
        })
    };
    let created = mcp_tool(
        &client,
        token,
        "create_chat",
        json!({"project":"shared","harness":"codex","prompt":"hello"}),
    )
    .await
    .unwrap();
    assert_ne!(created["isError"], true, "{created}");

    // The run happens on the project's computer, under that computer's copy of the grant.
    tokio::time::timeout(Duration::from_secs(20), async {
        while runs.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the host ran the delegated work");
    let run = runs.lock().unwrap()[0].clone();
    assert!(!run.auto_approve);
    assert!(
        run.mcp
            .as_ref()
            .is_some_and(|mcp| mcp.env.contains_key("ZUSE_EXTERNAL_MCP_TOKEN")),
        "the host's agent inherits the connection's projects"
    );
    let chat = host.workspace.read_chats().unwrap().remove(0);
    assert_eq!(chat.device_id, "mcp-host");
    let transcript = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let read = mcp_tool(&client, token, "read_chat", json!({"chat":chat.id}))
                .await
                .unwrap()
                .to_string();
            if read.contains("remote reply") {
                return read;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the transcript is read from the host");
    assert!(transcript.contains("remote reply"));

    let connection = client
        .call("ManageMcpConnections", json!({"action":"list"}))
        .await
        .unwrap()[0]["id"]
        .clone();
    client
        .call(
            "ManageMcpConnections",
            json!({"action":"revoke","id":connection}),
        )
        .await
        .unwrap();
    assert!(
        mcp_tool(&client, token, "list_projects", json!({}))
            .await
            .is_err()
    );
    // The host dropped its copy, and a late call cannot bring it back.
    let late = zuse_rpc::memory_client(host.rpc_service())
        .call(
            methods::DELEGATED_MCP_REQUEST,
            json!({"grant":{"id":connection,"name":"Assistant","projects":["shared"],"execute":true,
                "expiresAt":i64::MAX},"method":methods::WATCH_SPACES,"params":{}}),
        )
        .await;
    assert!(late.is_err());
    mirror.abort();
    entry.shutdown().await;
    host.shutdown().await;
}
