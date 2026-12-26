//! Drivers against stand-ins that answer as each provider's own API
//! reference says, plus rules every driver keeps.
use super::{
    MachineState, ProviderError, contract::*, drivers::*, instabox::Instabox, morph::Morph,
    plugin::ProviderConfig, sprites::Sprites, vercel::Vercel,
};
use axum::{
    Router,
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, Uri},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

type Seen = Arc<Mutex<Vec<(String, Value)>>>;
type Server = tokio_util::task::AbortOnDropHandle<()>;

/// Serves `answer("METHOD /path?query", body)`; records every request.
async fn serve(
    answer: impl Fn(&str, &Value) -> (u16, String) + Clone + Send + Sync + 'static,
) -> (String, Seen, Server) {
    let seen = Seen::default();
    let log = seen.clone();
    let app = Router::new().fallback(
        move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
            let (answer, log) = (answer.clone(), log.clone());
            async move {
                assert_eq!(headers["authorization"], "Bearer test-key");
                let call = format!("{method} {uri}");
                let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let (status, text) = answer(&call, &body);
                log.lock().unwrap().push((call, body));
                (StatusCode::from_u16(status).unwrap(), text)
            }
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    (endpoint, seen, server)
}
fn config(manifest: &'static super::manifest::ProviderManifest) -> ProviderConfig {
    ProviderConfig::from_env(manifest, |env| {
        let field = manifest.config.iter().find(|f| f.env == env)?;
        field.required.then(|| "test-key".to_owned())
    })
    .unwrap()
}
macro_rules! driver {
    ($driver:ident, $module:ident, $answer:expr) => {{
        let (endpoint, seen, server) = serve($answer).await;
        let mut driver = $driver::from_config(&config(&super::$module::MANIFEST)).unwrap();
        driver.rest.test_endpoint(endpoint);
        (driver, seen, server)
    }};
}
fn calls(seen: &Seen) -> Vec<String> {
    seen.lock()
        .unwrap()
        .iter()
        .map(|(c, _)| c.clone())
        .collect()
}
fn sent(seen: &Seen, call: &str) -> Value {
    let seen = seen.lock().unwrap();
    let found = seen.iter().find(|(c, _)| c == call);
    found
        .unwrap_or_else(|| panic!("no {call}: {seen:?}"))
        .1
        .clone()
}
fn ok(value: Value) -> (u16, String) {
    (200, value.to_string())
}
fn request<'a>(artifact: &'a str, size: &'a str) -> Allocation<'a> {
    Allocation {
        artifact,
        artifact_binding: None,
        name: "task-one",
        operation_id: "op-one",
        size,
        lifetime_seconds: 3600,
    }
}

/// Requests to a memory-sleeping provider must not be refused by the trait's
/// default: the manifest and the adapter state the same thing.
#[tokio::test]
async fn memory_sleep_is_implemented_exactly_where_stated() {
    for plugin in PLUGINS {
        let manifest = plugin.manifest();
        let provider = plugin.connect(&config(manifest)).unwrap();
        // Refused by its receipt check or its default, never sent.
        let answer = provider
            .memory_operation(&ProviderOperation {
                resource_id: "machine".into(),
                operation_id: Some("not-one-of-theirs".into()),
                desired: DesiredState::Running,
            })
            .await;
        assert_eq!(
            answer.unwrap_err() == ProviderError::InvalidResponse,
            manifest.memory_sleep,
            "{:?}",
            manifest.id
        );
        assert_eq!(provider.id(), manifest.id);
        assert!(!manifest.label.is_empty());
        assert!(manifest.keys_url.starts_with("https://"));
        assert!(manifest.config.iter().all(|field| !field.label.is_empty()));
    }
}

#[test]
fn uploads_stay_under_the_argument_limit_and_rebuild_the_file() {
    let dir = std::env::temp_dir().join(format!("zuse-upload-{}", uuid::Uuid::new_v4()));
    let path = dir.join("it's a file");
    for len in [0, 5, 300_000, 1024 * 1024] {
        let contents: Vec<u8> = (0..len).map(|i| (i * 7 % 251) as u8).collect();
        for command in upload_commands(path.to_str().unwrap(), &contents, "part") {
            assert!(command.len() < 128 * 1024);
            let shell = std::process::Command::new("/bin/sh")
                .args(["-c", &command])
                .status();
            assert!(shell.unwrap().success());
        }
        assert!(std::fs::read(&path).unwrap() == contents, "{len}");
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn instabox_reads_every_page_before_it_calls_a_machine_absent() {
    let (driver, seen, _server) = driver!(Instabox, instabox, |call, _| {
        let row = |id: &str| json!({"id":id,"state":"running","metadata":{NAME_LABEL:id}});
        ok(match call {
            "GET /machines?limit=100" => json!({"machines":[row("other")],"nextCursor":"two"}),
            "GET /machines?limit=100&cursor=two" => {
                json!({"machines":[row("task-one")],"nextCursor":null})
            }
            "POST /machines" => json!({"machineId":"m1"}),
            _ => panic!("{call}"),
        })
    });
    let found = driver.find_allocation("task-one").await.unwrap().unwrap();
    assert_eq!(found.id, "task-one");
    assert!(driver.find_allocation("absent").await.unwrap().is_none());
    driver.allocate(&request("tpl", "default")).await.unwrap();
    let body = sent(&seen, "POST /machines");
    assert_eq!(
        (&body["vcpus"], &body["memMiB"]),
        (&json!(4), &json!(16384))
    );
}

#[tokio::test]
async fn morph_lifecycle() {
    let (driver, seen, _server) = driver!(Morph, morph, |call, _| {
        let row = |status: &str, paused: bool| {
            json!({"id":"m1","created":2,"status":status,"paused":paused,
                "spec":{"vcpus":4,"memory":16384},"metadata":{NAME_LABEL:"task-one"}})
        };
        ok(match call {
            "GET /instance" => json!({"data":[row("ready",false)]}),
            "GET /instance/m1" => row("ready", true),
            "POST /snapshot/snap/boot" => row("pending", false),
            "POST /instance/m1/pause" => row("paused", true),
            "POST /instance/m1/exec" => json!({"exit_code":0,"stdout":"hi","stderr":""}),
            "DELETE /instance/m1" => return (204, String::new()),
            _ => return (404, String::new()),
        })
    });
    let listed = driver.list_machines().await.unwrap().unwrap();
    assert_eq!(listed[0].name, "task-one");
    assert_eq!(listed[0].created_at_ms, Some(2000));
    driver.allocate(&request("snap", "default")).await.unwrap();
    let body = sent(&seen, "POST /snapshot/snap/boot");
    assert_eq!(
        (&body["vcpus"], &body["memory"]),
        (&json!(4), &json!(16384))
    );
    let slept = driver.sleep_memory("m1").await.unwrap();
    assert_eq!(
        driver.memory_operation(&slept).await.unwrap(),
        OperationState::Completed
    );
    assert_eq!(driver.execute("m1", "echo hi").await.unwrap().stdout, b"hi");
    assert_eq!(
        sent(&seen, "POST /instance/m1/exec"),
        json!({"command":["echo hi"]})
    );
    driver.delete("m1").await.unwrap();
}

#[tokio::test]
async fn sprites_fork_a_template_and_clean_up_a_failed_one() {
    let lines = |events: &[Value]| {
        let text: String = events.iter().map(|e| format!("{e}\n")).collect();
        (200, text)
    };
    let (driver, seen, _server) = driver!(Sprites, sprites, move |call, body| match call {
        "POST /sprites/base/fork" => lines(&[json!({"type":"fork"})]),
        "PUT /sprites/task-one" if body["config"]["max_cpus"] == 8 => (402, String::new()),
        "PUT /sprites/task-one" => ok(json!({})),
        "POST /sprites/task-one/start" => lines(&[json!({"type":"vm"})]),
        "POST /sprites/task-one/stop" => {
            lines(&[json!({"type":"error","error":{"code":"internal","message":"no"}})])
        }
        // "hé" and a byte that is not text.
        "POST /sprites/task-one/exec" => lines(&[
            json!({"type":"exec_status"}),
            json!({"type":"exec","exit_status":0,"encoding":"base64","stdout":"aMOp/w=="}),
        ]),
        "DELETE /sprites/task-one" => (204, String::new()),
        "GET /sprites/task-one" => ok(json!({"name":"task-one","status":"warm"})),
        _ => (404, String::new()),
    });
    let made = driver
        .allocate(&request("base@v1", "default"))
        .await
        .unwrap();
    assert_eq!(made.id, "task-one");
    let config = sent(&seen, "PUT /sprites/task-one");
    assert_eq!(config["config"]["auto_idle"], false);
    assert_eq!(config["config"]["max_ram_gb"], 16);
    let slept = driver.inspect("task-one").await.unwrap().unwrap();
    assert_eq!(slept.state, MachineState::Stopped);
    let ran = driver.execute("task-one", "x").await.unwrap();
    assert_eq!(ran.stdout, [b'h', 0xc3, 0xa9, 0xff]);
    // An error at the end of a stream that began well is still an error.
    assert_eq!(
        driver.sleep("task-one").await.unwrap_err(),
        ProviderError::OutcomeUnknown
    );
    assert!(!calls(&seen).contains(&"DELETE /sprites/task-one".to_owned()));
    assert_eq!(
        driver
            .allocate(&request("base@v1", "large"))
            .await
            .unwrap_err(),
        ProviderError::Rejected
    );
    assert_eq!(calls(&seen).last().unwrap(), "DELETE /sprites/task-one");
    assert_eq!(
        driver
            .allocate(&request("base", "default"))
            .await
            .unwrap_err(),
        ProviderError::Rejected
    );
}

#[tokio::test]
async fn vercel_lifecycle() {
    let state = Arc::new(Mutex::new(("running", 60)));
    let now = state.clone();
    let (driver, seen, _server) = driver!(Vercel, vercel, move |call, _| {
        let (status, minutes) = *now.lock().unwrap();
        let sandbox = json!({"name":"task-one","status":status,"currentSessionId":"s1",
            "vcpus":8,"memory":16384,"createdAt":7,
            "expiresAt":chrono::Utc::now().timestamp_millis() + minutes * 60_000});
        ok(match call {
            "GET /v2/sandboxes/task-one?projectId=test-key"
            | "GET /v2/sandboxes/task-one?projectId=test-key&resume=true"
            | "POST /v3/sandboxes" => json!({"sandbox":sandbox,"session":{"status":"running"}}),
            "GET /v2/sandboxes?project=test-key&limit=50" => {
                json!({"sandboxes":[sandbox],"pagination":{"count":1,"next":"two"}})
            }
            "GET /v2/sandboxes?project=test-key&limit=50&cursor=two" => {
                json!({"sandboxes":[],"pagination":{"count":0,"next":null}})
            }
            "POST /v2/sandboxes/sessions/s1/cmd" => {
                let lines = [
                    json!({"command":{"id":"c1","exitCode":null}}),
                    json!({"stream":"stdout","data":"h"}),
                    json!({"stream":"stderr","data":"no"}),
                    json!({"stream":"stdout","data":"i"}),
                    json!({"command":{"id":"c1","exitCode":2}}),
                ];
                return (200, lines.map(|l| l.to_string()).join("\n"));
            }
            "POST /v2/sandboxes/sessions/s1/stop"
            | "POST /v2/sandboxes/sessions/s1/extend-timeout" => json!({}),
            _ => return (404, String::new()),
        })
    });
    driver.allocate(&request("snap", "default")).await.unwrap();
    let body = sent(&seen, "POST /v3/sandboxes");
    assert_eq!(body["resources"], json!({"vcpus":8,"memory":16384}));
    assert_eq!(body["snapshotExpiration"], 0);
    assert_eq!(driver.list_machines().await.unwrap().unwrap().len(), 1);
    let ran = driver.execute("task-one", "x").await.unwrap();
    assert_eq!(
        (ran.exit_code, ran.stdout.as_slice(), ran.stderr.as_slice()),
        (2, &b"hi"[..], &b"no"[..])
    );
    // Plenty of time left: extending adds up, so it waits.
    let extend = "POST /v2/sandboxes/sessions/s1/extend-timeout".to_owned();
    driver.keep_running("task-one").await.unwrap();
    assert!(!calls(&seen).contains(&extend));
    *state.lock().unwrap() = ("running", 20);
    driver.keep_running("task-one").await.unwrap();
    assert!(calls(&seen).contains(&extend));
    driver.sleep("task-one").await.unwrap();
    // Asleep: nothing to run in, and a second sleep is already done.
    *state.lock().unwrap() = ("stopped", 0);
    let before = calls(&seen).len();
    let slept = driver.sleep("task-one").await.unwrap();
    assert_eq!(calls(&seen).len(), before + 1);
    assert_eq!(
        driver.operation(&slept).await.unwrap(),
        OperationState::Completed
    );
    assert!(matches!(
        driver.execute("task-one", "x").await,
        Err(ProviderError::Unavailable)
    ));
}
