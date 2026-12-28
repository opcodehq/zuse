//! 1Password references through the engine's calls, with a made-up `op` on the
//! PATH. Every value here is invented.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zuse_engine::{Engine, EngineConfig, EngineRuntime, HarnessId};
use zuse_rpc::{RpcClient, memory_client, methods};

/// What the made-up vault holds. It may appear nowhere but where it is used.
const VALUE: &str = "made-up-value-kept-in-1password";
const REFERENCE: &str = "op://Work/Fixture/credential";
const LOCKED: &str = "op://Work/Locked/credential";
const CHAT: &str = "chat-secrets";

/// One tool for the whole process: the PATH is read before any engine starts.
static TOOL: LazyLock<tempfile::TempDir> = LazyLock::new(|| {
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("op");
    let script = format!(
        r#"#!/bin/sh
case "$*" in
  *"{REFERENCE}"*) printf '%s' '{VALUE}' ;;
  *"{LOCKED}"*) echo '[ERROR] authorization prompt dismissed, please try again' >&2; exit 1 ;;
  *) echo '[ERROR] could not read secret: "Gone" isn'"'"'t an item in the "Work" vault' >&2; exit 1 ;;
esac
"#
    );
    std::fs::write(&tool, script).unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    // SAFETY: runs once, before this process starts an engine.
    unsafe {
        std::env::set_var("PATH", format!("{}:{path}", dir.path().display()));
        std::env::set_var("ZUSE_NO_LOGIN_SHELL", "1");
    }
    dir
});

struct Fixture {
    dir: tempfile::TempDir,
    runtime: EngineRuntime,
    client: Arc<RpcClient>,
}

impl Fixture {
    async fn start() -> Self {
        LazyLock::force(&TOOL);
        let dir = tempfile::tempdir().unwrap();
        let config = EngineConfig {
            data_dir: dir.path().join("data"),
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            ipc_port: 0,
            default_harness: HarnessId::Mock,
            org_id: None,
            workos_client_id: None,
        };
        let auth = Engine::build_auth(&config).await;
        let profile = Engine::resolve_profile(&config).unwrap();
        let runtime = Engine::assemble_runtime(&config, auth, profile)
            .await
            .unwrap();
        let client = Arc::new(memory_client(runtime.core().rpc_service()));
        Self {
            dir,
            runtime,
            client,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let reply = self.client.call(method, params).await;
        reply.map_err(|error| error.to_string())
    }

    fn transcript(&self) -> String {
        let chat = self.runtime.core().doc_host.open(CHAT).unwrap();
        // A snapshot between two writes of one entry doesn't read.
        let entries = chat.doc().read_entries().unwrap_or_default();
        serde_json::to_string(&entries).unwrap()
    }

    async fn wait_for(&self, text: &str) -> String {
        for _ in 0..1000 {
            let transcript = self.transcript();
            if transcript.contains(text) {
                return transcript;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        panic!("no {text} in {}", self.transcript());
    }

    async fn finish(self) {
        self.runtime.shutdown().await;
        assert_not_written(self.dir.path());
    }
}

fn assert_not_written(path: &Path) {
    for entry in std::fs::read_dir(path).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            assert_not_written(&path);
        } else if let Ok(bytes) = std::fs::read(&path) {
            let held = bytes.windows(VALUE.len()).any(|w| w == VALUE.as_bytes());
            assert!(!held, "the value was written to {}", path.display());
        }
    }
}

#[tokio::test]
async fn a_check_says_what_is_wrong_and_never_the_value() {
    let engine = Fixture::start().await;
    for (reference, problem) in [
        (REFERENCE, None),
        (LOCKED, Some("locked")),
        ("op://Work/Gone/credential", Some("notFound")),
        ("op://Work/Fixture", Some("malformed")),
    ] {
        let reply = engine
            .call(
                methods::CHECK_SECRET_REFERENCE,
                json!({ "reference": reference }),
            )
            .await
            .unwrap();
        assert_eq!(reply["problem"].as_str(), problem, "{reference}");
        assert_eq!(reply["message"].is_string(), problem.is_some());
        assert!(!reply.to_string().contains(VALUE));
    }
    engine.finish().await;
}

/// A model server that notes the key each request came with.
async fn model_server() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let keys = Arc::new(Mutex::new(Vec::new()));
    let seen = keys.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = vec![0; 8192];
            let read = socket.read(&mut request).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..read]).into_owned();
            let key = request
                .lines()
                .find_map(|line| line.strip_prefix("authorization: Bearer "))
                .unwrap_or_default();
            seen.lock().unwrap().push(key.to_owned());
            let body = r#"{"data":[{"id":"fixture-model"}]}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    (url, keys)
}

#[tokio::test]
async fn a_provider_keeps_the_reference_and_sends_the_value() {
    let engine = Fixture::start().await;
    let (url, keys) = model_server().await;
    let save =
        |key: &str| json!({"label": "Fixture", "endpoint": url, "apiKey": key, "cloudSync": true});
    let saved = engine
        .call(methods::SAVE_INFERENCE_ENDPOINT, save(REFERENCE))
        .await
        .unwrap();
    assert_eq!(saved[0]["secretReference"], REFERENCE);
    assert_eq!(saved[0]["models"][0]["id"], "fixture-model");
    assert_eq!(*keys.lock().unwrap(), [VALUE]);

    let locked = json!({"endpoint": url, "apiKey": LOCKED});
    let error = engine
        .call(methods::PROBE_INFERENCE_ENDPOINT, locked)
        .await
        .unwrap_err();
    assert!(error.contains("1Password is locked"), "{error}");
    assert_eq!(
        keys.lock().unwrap().len(),
        1,
        "nothing is sent without a key"
    );

    let error = engine
        .call(methods::SAVE_INFERENCE_ENDPOINT, save("op://Work"))
        .await
        .unwrap_err();
    assert!(error.contains("op://vault/item/field"), "{error}");

    let set = json!({"id": "kimi", "apiKey": format!("\"{REFERENCE}\"")});
    let rows = engine.call(methods::SET_MODEL_API_KEY, set).await.unwrap();
    let rows = rows.as_array().unwrap();
    let kimi = rows.iter().find(|row| row["id"] == "kimi").unwrap();
    assert_eq!(kimi["secretReference"], REFERENCE);
    engine.finish().await;
}

/// An agent that repeats the variable it was given, as an unwise one might, or
/// waits when told to.
const AGENT: &str = r#"
import json, os, sys
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    method, result = request.get('method'), {}
    if method == 'initialize': result = {'protocolVersion': 1, 'agentCapabilities': {}, 'authMethods': []}
    elif method == 'session/new': result = {'sessionId': 'fixture'}
    elif method == 'session/prompt':
        if 'Wait' in json.dumps(request): continue
        text = 'length %d, value %s.' % (len(os.environ['FIXTURE_TOKEN']), os.environ['FIXTURE_TOKEN'])
        update = {'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': text}}
        print(json.dumps({'jsonrpc': '2.0', 'method': 'session/update', 'params': {'sessionId': 'fixture', 'update': update}}), flush=True)
        result = {'stopReason': 'end_turn'}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

impl Fixture {
    async fn set_token(&self, revision: u64, token: &str) {
        let script = self.dir.path().join("agent.py");
        std::fs::write(&script, AGENT).unwrap();
        let agent = json!({
            "id": "acp-fixture", "name": "Fixture", "command": "python3",
            "args": [script], "env": {"FIXTURE_TOKEN": token},
        });
        let params = json!({"agent": agent, "expectedRevision": revision});
        self.call(methods::SET_CUSTOM_ACP_AGENT, params)
            .await
            .unwrap();
    }

    async fn send(&self, prompt: &str) {
        let request = json!({
            "prompt": prompt, "cwd": self.dir.path(),
            "sandbox": "workspace-write", "autoApprove": true,
        });
        let harness = HarnessId::try_from("acp-fixture".to_owned()).unwrap();
        let sessions = &self.runtime.core().sessions;
        sessions
            .dispatch(
                CHAT,
                harness,
                serde_json::from_value(request).unwrap(),
                None,
            )
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn an_agent_gets_the_value_and_the_chat_does_not() {
    let engine = Fixture::start().await;
    engine.set_token(0, LOCKED).await;
    engine.send("Say your token").await;
    let failed = "FIXTURE_TOKEN: 1Password is locked";
    engine.wait_for(failed).await;

    engine.set_token(1, &format!("Bearer {REFERENCE}")).await;
    engine.send("Say your token").await;
    let length = "Bearer ".len() + VALUE.len();
    let said = format!("length {length}, value Bearer [redacted].");
    engine.wait_for(&said).await;
    engine.finish().await;
}

#[tokio::test]
async fn a_private_card_stays_open_until_its_reference_can_be_read() {
    let engine = Fixture::start().await;
    engine.set_token(0, "plain").await;
    engine.send("Wait").await;
    let sessions = engine.runtime.core().sessions.clone();
    while sessions.active_turn_count() == 0 {
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let client = engine.client.clone();
    let operation = json!({
        "mode": "command", "label": "Fixture token", "reason": "Sign in to the fixture",
        "program": "/bin/sh", "args": ["-c", "wc -c > received"],
        "cwd": engine.dir.path(), "delivery": "stdin",
    });
    let operation = tokio::spawn(async move {
        let params = json!({"chatId": CHAT, "operation": operation});
        client
            .call(methods::REQUEST_PRIVATE_OPERATION, params)
            .await
            .map_err(|error| error.to_string())
    });
    let transcript = engine.wait_for("private-secret:").await;
    let entries: Value = serde_json::from_str(&transcript).unwrap();
    let card = entries
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|entry| entry["parts"].as_array().unwrap())
        .find(|part| part["requestId"].is_string())
        .unwrap();
    let question = card["questions"][0]["id"].as_str().unwrap();
    let answer = |value: &str| {
        let secret = question.strip_prefix("private-secret:").unwrap();
        json!({"chatId": CHAT, "requestId": card["requestId"], "secretId": secret, "value": value})
    };

    let error = engine
        .call(methods::SUBMIT_PRIVATE_SECRET, answer(LOCKED))
        .await
        .unwrap_err();
    assert!(error.contains("1Password is locked"), "{error}");
    assert!(!operation.is_finished());

    engine
        .call(methods::SUBMIT_PRIVATE_SECRET, answer(REFERENCE))
        .await
        .unwrap();
    operation.await.unwrap().unwrap();
    let received = std::fs::read_to_string(engine.dir.path().join("received")).unwrap();
    assert_eq!(received.trim(), VALUE.len().to_string());
    sessions.interrupt(CHAT).await.unwrap();
    engine.finish().await;
}
