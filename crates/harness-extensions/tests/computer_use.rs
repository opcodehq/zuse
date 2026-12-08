#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Command, sync::Arc};
use tokio_util::sync::CancellationToken;
use zuse_harness::{Error, PermissionMode, ToolContext, native_tools::Extensions};
use zuse_harness_extensions::Registry;

fn configure(profile: &Path, executable: &Path, trusted: bool) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/computer-use-config.py");
    let mut command = Command::new("python3");
    command.arg(script).arg("--cu").arg(executable);
    if trusted {
        command.arg("--trust-desktop");
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::create_dir_all(profile.join("harness")).unwrap();
    std::fs::write(profile.join("harness/extensions.json"), output.stdout).unwrap();
}

fn context() -> ToolContext {
    ToolContext {
        agent_id: "cu-compatibility".into(),
        call_id: "discover-only".into(),
        cancel: CancellationToken::new(),
        permission_mode: PermissionMode::Default,
        read_only: false,
    }
}

#[tokio::test]
async fn changing_runtime_retires_desktop_authority_on_old_scopes() {
    let root = tempfile::tempdir().unwrap();
    configure(root.path(), Path::new("/bin/sh"), true);
    let live = zuse_harness_extensions::live::LiveRegistry::load(root.path()).unwrap();
    let old = live
        .current()
        .scope(root.path().into(), Arc::new(|| "ask".into()))
        .unwrap();
    assert!(old.computer_use());
    configure(root.path(), Path::new("/bin/sh"), false);
    live.reload().unwrap();
    assert!(!old.computer_use());
    assert!(old.tools("opcode-cu", None, context()).await.is_err());
    configure(root.path(), Path::new("/bin/sh"), true);
    live.reload().unwrap();
    assert!(!old.computer_use());
    assert!(
        live.current()
            .scope(root.path().into(), Arc::new(|| "ask".into()))
            .unwrap()
            .computer_use()
    );
}

#[tokio::test]
async fn a_settings_change_interrupts_every_call_and_stops_the_runtime() {
    let root = tempfile::tempdir().unwrap();
    let peer = root.path().join("cu-fixture");
    let calls = root.path().join("calls");
    // Accepts input and never answers, like a long action under way.
    std::fs::write(
        &peer,
        format!(
            r#"#!/usr/bin/env python3
import sys,json,os
for line in sys.stdin:
 p=json.loads(line)
 if 'id' not in p:continue
 if p.get('method')=='tools/call':
  with open({calls:?},'a') as f:f.write(str(os.getpid())+'\n')
  continue
 result={{'protocolVersion':p['params']['protocolVersion'],'capabilities':{{'tools':{{}}}},'serverInfo':{{'name':'fixture','version':'1'}}}}
 print(json.dumps({{'jsonrpc':'2.0','id':p['id'],'result':result}}),flush=True)
"#,
            calls = calls.to_str().unwrap()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&peer, std::fs::Permissions::from_mode(0o700)).unwrap();
    configure(root.path(), &peer, true);
    let live = zuse_harness_extensions::live::LiveRegistry::load(root.path()).unwrap();
    assert!(live.computer_use().is_some());
    let running = ["chat-a", "chat-b"].map(|chat| {
        let scope = live
            .current()
            .scope(root.path().into(), Arc::new(move || chat.into()))
            .unwrap();
        tokio::spawn(async move {
            scope
                .call(
                    "opcode-cu",
                    "desktop_type",
                    serde_json::json!({}),
                    context(),
                )
                .await
        })
    });
    let pids = || -> Vec<i32> {
        std::fs::read_to_string(&calls)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.parse().ok())
            .collect()
    };
    let wait = std::time::Duration::from_secs(20);
    tokio::time::timeout(wait, async {
        while pids().len() < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("both calls reach their runtime");
    configure(root.path(), &peer, false);
    live.reload().unwrap();
    assert!(live.computer_use().is_none());
    for call in running {
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), call)
            .await
            .expect("calls end at once")
            .unwrap();
        assert!(matches!(result, Err(zuse_harness::Error::Paused(_))));
    }
    tokio::time::timeout(wait, async {
        // SAFETY: signal 0 only asks whether the process still exists.
        while pids()
            .into_iter()
            .any(|pid| unsafe { libc::kill(pid, 0) } == 0)
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the runtimes holding unfinished input are gone");
}

/// A connected runtime that accepts every call, records its name and never answers.
async fn silent_runtime(root: &Path, names: &[&str]) -> Arc<dyn Extensions> {
    let peer = root.join("silent-fixture");
    std::fs::write(
        &peer,
        format!(
            r#"#!/usr/bin/env python3
import sys,json
for line in sys.stdin:
 p=json.loads(line)
 if 'id' not in p:continue
 if p.get('method')=='tools/call':
  with open({calls:?},'a') as f:f.write(p['params']['name']+'\n')
  continue
 if p.get('method')=='tools/list':result={{'tools':[]}}
 else:result={{'protocolVersion':p['params']['protocolVersion'],'capabilities':{{'tools':{{}}}},'serverInfo':{{'name':'fixture','version':'1'}}}}
 print(json.dumps({{'jsonrpc':'2.0','id':p['id'],'result':result}}),flush=True)
"#,
            calls = root.join("calls").to_str().unwrap()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&peer, std::fs::Permissions::from_mode(0o700)).unwrap();
    let servers: serde_json::Map<String, Value> = names
        .iter()
        .map(|name| {
            let server = json!({"trusted":true,"connection":{"type":"stdio","executable":peer}});
            (name.to_string(), server)
        })
        .collect();
    std::fs::create_dir_all(root.join("harness")).unwrap();
    std::fs::write(
        root.join("harness/extensions.json"),
        json!({ "servers": servers }).to_string(),
    )
    .unwrap();
    let scope = Registry::load(root)
        .unwrap()
        .scope(root.into(), Arc::new(|| "ask".into()))
        .unwrap();
    for name in names {
        scope.tools(name, None, context()).await.unwrap();
    }
    scope
}

/// How long the host waits for a call that is never answered, and what it says.
async fn unanswered(
    scope: &dyn Extensions,
    server: &str,
    tool: &str,
    input: Value,
) -> (u64, Error) {
    // Connect in real time; only the deadline itself runs on the paused clock.
    scope.tools(server, None, context()).await.unwrap();
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let result = scope.call(server, tool, input, context()).await;
    let waited = started.elapsed().as_secs();
    tokio::time::resume();
    (waited, result.expect_err("the runtime never answers"))
}

#[tokio::test]
async fn the_longest_wait_leaves_the_runtime_time_to_answer() {
    let root = tempfile::tempdir().unwrap();
    let scope = silent_runtime(root.path(), &["opcode-cu"]).await;
    for (timeout, least) in [(json!(30000), 40), (json!(5000), 30), (Value::Null, 30)] {
        let input = json!({"app":"42","waitText":"never","timeoutMs":timeout});
        let (waited, error) = unanswered(&*scope, "opcode-cu", "desktop_wait", input).await;
        assert!((least..=50).contains(&waited), "{timeout}: {waited}s");
        assert!(matches!(error, Error::Tool(_)), "{error:?}");
    }
    // Nothing the agent supplies can hold the host longer than the longest wait.
    let input = json!({"app":"42","waitText":"never","timeoutMs":u64::MAX});
    let (waited, _) = unanswered(&*scope, "opcode-cu", "desktop_wait", input).await;
    assert!(waited <= 50, "{waited}s");
}

/// Cutting a batch off would discard its account of which steps completed.
#[tokio::test]
async fn the_longest_batch_can_report_but_losing_one_stays_uncertain() {
    let root = tempfile::tempdir().unwrap();
    let scope = silent_runtime(root.path(), &["opcode-cu", "other"]).await;
    for (server, operation, timeout, expected) in [
        ("opcode-cu", "batch", json!(30000), 45),
        ("opcode-cu", "batch", json!(u64::MAX), 45),
        ("opcode-cu", "batch", Value::Null, 30),
        ("opcode-cu", "click", json!(30000), 30),
        ("other", "batch", json!(30000), 30),
    ] {
        let input = json!({"operation":operation,"timeoutMs":timeout});
        let (waited, error) = unanswered(&*scope, server, "desktop_browser", input).await;
        assert_eq!(waited, expected, "{server} {operation} {timeout}");
        assert!(matches!(error, Error::Paused(_)), "{error:?}");
    }
}

#[tokio::test]
async fn only_trusted_desktop_reads_time_out_as_ordinary_failures() {
    let root = tempfile::tempdir().unwrap();
    let scope = silent_runtime(root.path(), &["opcode-cu", "other", "opcode-cu-2"]).await;
    let target = json!({"app":"42","timeoutMs":30000});
    for tool in ["desktop_observe", "desktop_windows", "desktop_capture"] {
        let (waited, error) = unanswered(&*scope, "opcode-cu", tool, target.clone()).await;
        assert_eq!(waited, 30, "{tool}");
        assert!(matches!(&error, Error::Tool(text) if text.contains("No input was sent")));
    }
    for (server, tool, input) in [
        // Anything that can act, including reads the host does not recognize.
        ("opcode-cu", "desktop_click", target.clone()),
        ("opcode-cu", "desktop_type", target.clone()),
        ("opcode-cu", "desktop_launch", target.clone()),
        ("opcode-cu", "desktop_resume", json!({})),
        (
            "opcode-cu",
            "desktop_browser",
            json!({"operation":"observe"}),
        ),
        ("opcode-cu", "desktop_observe_all", target.clone()),
        // Saving a capture writes a file.
        (
            "opcode-cu",
            "desktop_capture",
            json!({"app":"42","outputPath":"/tmp/x"}),
        ),
        // The same names on any other server mean nothing.
        ("other", "desktop_wait", target.clone()),
        ("opcode-cu-2", "desktop_observe", target.clone()),
    ] {
        let (waited, error) = unanswered(&*scope, server, tool, input).await;
        assert_eq!(waited, 30, "{server} {tool}");
        assert!(
            matches!(error, Error::Paused(_)),
            "{server} {tool}: {error:?}"
        );
    }
    let calls = std::fs::read_to_string(root.path().join("calls")).unwrap();
    for tool in ["desktop_click", "desktop_type", "desktop_launch"] {
        assert!(
            calls.lines().filter(|call| *call == tool).count() <= 1,
            "{tool} was replayed"
        );
    }
}

#[tokio::test]
async fn cancelling_a_wait_ends_it_at_once() {
    let root = tempfile::tempdir().unwrap();
    let scope = silent_runtime(root.path(), &["opcode-cu"]).await;
    let context = context();
    let cancel = context.cancel.clone();
    let call = tokio::spawn(async move {
        let input = json!({"app":"42","waitText":"never","timeoutMs":30000});
        scope
            .call("opcode-cu", "desktop_wait", input, context)
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    cancel.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(2), call)
        .await
        .expect("stopping does not sit out the wait")
        .unwrap();
    assert!(matches!(result, Err(Error::Interrupted)));
}

#[tokio::test]
async fn generated_configuration_requires_explicit_trust() {
    let root = tempfile::tempdir().unwrap();
    let executable = root.path().join("cu-fixture");
    std::fs::write(
        &executable,
        "#!/bin/sh\nprintf started > untrusted-started\nexit 99\n",
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    configure(root.path(), &executable, false);
    let registry = Registry::load(root.path()).unwrap();
    let scope = registry
        .scope(root.path().into(), Arc::new(|| "ask".into()))
        .unwrap();
    assert_eq!(scope.servers()["servers"][0]["trusted"], false);
    assert!(!scope.computer_use());
    assert!(!scope.read_only("opcode-cu", "desktop_observe"));
    assert!(scope.tools("opcode-cu", None, context()).await.is_err());
    assert!(!root.path().join("untrusted-started").exists());
    configure(root.path(), &executable, true);
    let registry = Registry::load(root.path()).unwrap();
    let scope = registry
        .scope(root.path().into(), Arc::new(|| "ask".into()))
        .unwrap();
    assert!(scope.computer_use());
    assert!(!root.path().join("untrusted-started").exists());
}

#[tokio::test]
#[ignore = "explicitly run with CU_EXECUTABLE pointing to a trusted installed CU CLI; discovery only"]
async fn installed_cu_mcp_catalog_is_compatible() {
    let executable = std::env::var_os("CU_EXECUTABLE").expect("Set CU_EXECUTABLE explicitly");
    let root = tempfile::tempdir().unwrap();
    configure(root.path(), Path::new(&executable), true);
    let registry = Registry::load(root.path()).unwrap();
    let scope = registry
        .scope(root.path().into(), Arc::new(|| "ask".into()))
        .unwrap();
    let page = scope.tools("opcode-cu", None, context()).await.unwrap();
    assert!(scope.computer_use());
    let tools = page["tools"].as_array().unwrap();
    for name in [
        "desktop_status",
        "desktop_observe",
        "desktop_execute",
        "desktop_pause",
    ] {
        assert!(
            tools.iter().any(|tool| tool["name"] == name),
            "Missing {name}"
        );
        assert!(!scope.read_only("opcode-cu", name));
    }
    assert!(!tools.iter().any(|tool| tool["name"] == "desktop_workflow"));
}
