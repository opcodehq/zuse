//! A key pasted into the message box, from the client that took it to the agent
//! that uses it. The value is made up.
#![cfg(unix)]

use serde_json::json;
use std::{path::Path, sync::Arc, time::Duration};
use zuse_engine::{Engine, EngineConfig, HarnessId};
use zuse_protocol::pasted_keys::{KeyPlace, StoredPastedKey, pasted_key_link};
use zuse_rpc::{memory_client, methods};

const VALUE: &str = "made-up-value-kept-out-of-the-chat";
const CHAT: &str = "chat-pasted-key";

/// An agent that reads the file it is told about and repeats what is in it, as
/// an unwise one might.
const AGENT: &str = r#"
import json, re, sys
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    method, result = request.get('method'), {}
    if method == 'initialize': result = {'protocolVersion': 1, 'agentCapabilities': {}, 'authMethods': []}
    elif method == 'session/new': result = {'sessionId': 'fixture'}
    elif method == 'session/prompt':
        prompt = ' '.join(block.get('text', '') for block in request['params']['prompt'])
        key = open(re.search(r'private file (/[^,]+),', prompt).group(1)).read()
        text = 'length %d, value %s.' % (len(key), key)
        update = {'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': text}}
        print(json.dumps({'jsonrpc': '2.0', 'method': 'session/update', 'params': {'sessionId': 'fixture', 'update': update}}), flush=True)
        result = {'stopReason': 'end_turn'}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

/// The files under `path` that hold the value.
fn holding(path: &Path) -> Vec<std::path::PathBuf> {
    let entries = std::fs::read_dir(path).unwrap().flatten();
    entries
        .flat_map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                return holding(&path);
            }
            let bytes = std::fs::read(&path).unwrap_or_default();
            let held = bytes.windows(VALUE.len()).any(|w| w == VALUE.as_bytes());
            held.then_some(path).into_iter().collect()
        })
        .collect()
}

#[tokio::test]
async fn an_agent_can_use_a_pasted_key_and_the_chat_never_has_it() {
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
    let core = runtime.core();
    let client = Arc::new(memory_client(core.rpc_service()));

    let missing = client
        .call(methods::STORE_PASTED_KEY, json!({"value": 7}))
        .await
        .unwrap_err();
    assert!(!missing.to_string().contains('7'), "{missing}");
    let stored: StoredPastedKey = client
        .call_as(methods::STORE_PASTED_KEY, json!({"value": VALUE}))
        .await
        .unwrap();

    let script = dir.path().join("agent.py");
    std::fs::write(&script, AGENT).unwrap();
    let agent =
        json!({"id": "acp-fixture", "name": "Fixture", "command": "python3", "args": [script]});
    let params = json!({"agent": agent, "expectedRevision": 0});
    client
        .call(methods::SET_CUSTOM_ACP_AGENT, params)
        .await
        .unwrap();
    let chip = pasted_key_link("FIXTURE_TOKEN", &KeyPlace::File(stored.path.clone()));
    let request = json!({
        "prompt": format!("Use {chip} to sign in"), "cwd": dir.path(),
        "sandbox": "workspace-write", "autoApprove": true,
    });
    core.sessions
        .dispatch(
            CHAT,
            HarnessId::try_from("acp-fixture".to_owned()).unwrap(),
            serde_json::from_value(request).unwrap(),
            None,
        )
        .await
        .unwrap();

    let said = format!("length {}, value [redacted].", VALUE.len());
    let transcript = || {
        let chat = core.doc_host.open(CHAT).unwrap();
        // A snapshot between two writes of one entry doesn't read.
        serde_json::to_string(&chat.doc().read_entries().unwrap_or_default()).unwrap()
    };
    let mut tries = 0;
    while !transcript().contains(&said) {
        tries += 1;
        assert!(tries < 1000, "no {said} in {}", transcript());
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(transcript().contains("zuse-secret:"));
    runtime.shutdown().await;
    assert_eq!(holding(dir.path()), [Path::new(&stored.path)]);
}
