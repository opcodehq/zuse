//! Allocation brings a restored machine to its plan size and confirms it.
use super::ProviderError;
use super::boxd::Boxd;
use super::boxd_wire as wire;
use super::contract::{Allocation, Provider};
use axum::{
    body::{Body, Bytes},
    extract::{Path, State},
    http::Response,
    routing::post,
};
use prost::Message;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const GIB: u64 = 1 << 30;

/// What the fake reports: the snapshot's captured size, then one GetVm reply
/// per read (the last repeats) and the size a resize persists.
#[derive(Default)]
struct Script {
    snapshot: (u32, u64),
    reads: Vec<(u32, u64)>,
    persisted: (u32, u64),
    resizes: Vec<(u32, u64)>,
    methods: Vec<String>,
}
type Shared = Arc<Mutex<Script>>;

fn reply(message: impl Message) -> Response<Body> {
    let payload = message.encode_to_vec();
    let mut bytes = vec![0];
    bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&payload);
    let trailer = b"grpc-status: 0\r\n";
    bytes.push(0x80);
    bytes.extend_from_slice(&(trailer.len() as u32).to_be_bytes());
    bytes.extend_from_slice(trailer);
    Response::builder()
        .header("content-type", "application/grpc-web+proto")
        .body(Body::from(bytes))
        .unwrap()
}

async fn token() -> axum::Json<serde_json::Value> {
    axum::Json(
        serde_json::json!({"token":"fixture-token","expires_at":chrono::Utc::now().timestamp()+3600}),
    )
}

async fn rpc(
    State(script): State<Shared>,
    Path(method): Path<String>,
    body: Bytes,
) -> Response<Body> {
    let mut script = script.lock().unwrap();
    script.methods.push(method.clone());
    match method.as_str() {
        "CreateVmFromSnapshot" => reply(wire::CreatedMachine {
            vm_id: "vm-one".into(),
            name: "zr-one".into(),
            status: "running".into(),
        }),
        "GetSnapshot" => reply(wire::SnapshotResponse {
            snapshot: Some(wire::SnapshotInfo {
                snapshot_id: "snap_one".into(),
                name: "zuse-base-one".into(),
                version: 1,
                status: "ready".into(),
                vcpu: script.snapshot.0,
                memory_bytes: script.snapshot.1,
                created_at: 1,
                updated_at: 1,
                ..Default::default()
            }),
        }),
        "GetVm" => {
            let (vcpu, memory_bytes) = if script.reads.len() > 1 {
                script.reads.remove(0)
            } else {
                script.reads[0]
            };
            reply(wire::MachineDetails {
                vm_id: "vm-one".into(),
                name: "zr-one".into(),
                status: "running".into(),
                vcpu,
                memory_bytes,
                ..Default::default()
            })
        }
        "ResizeVm" => {
            let request = wire::Resize::decode(&body[5..]).unwrap();
            assert_eq!(request.vm_id, "vm-one");
            script.resizes.push((request.vcpu, request.memory_bytes));
            reply(wire::Resized {
                vcpu: script.persisted.0,
                memory_bytes: script.persisted.1,
                rebooted: true,
            })
        }
        _ => panic!("Unexpected provider operation"),
    }
}

async fn serve(script: Script) -> (Boxd, Shared, tokio::task::JoinHandle<()>) {
    let script = Arc::new(Mutex::new(script));
    let app = axum::Router::new()
        .route("/token", post(token))
        .route("/boxd.api.v1.BoxdApi/{method}", post(rpc))
        .with_state(script.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut provider = Boxd::new("fixture-api-key".into(), Some("fixture-org".into())).unwrap();
    provider.set_test_endpoint(format!("http://{address}"));
    provider.size_checks = (4, Duration::from_millis(1));
    (provider, script, server)
}

async fn allocate(provider: &Boxd, size: &str) -> Result<(), ProviderError> {
    provider
        .allocate(&Allocation {
            artifact: "snap_one",
            artifact_binding: None,
            name: "zr-one",
            operation_id: "operation-one",
            size,
            lifetime_seconds: 3600,
        })
        .await
        .map(|machine| assert_eq!(machine.id, "vm-one"))
}

#[tokio::test]
async fn a_machine_restored_below_its_plan_is_resized_even_when_boxd_already_reports_the_plan() {
    // Incident 2026-11-29: GetVm right after create said 4/16 while the guest
    // ran the snapshot's 1 vCPU, so the resize was skipped.
    let (provider, script, server) = serve(Script {
        snapshot: (1, 4 * GIB),
        reads: vec![(4, 16 * GIB)],
        persisted: (4, 16 * GIB),
        ..Default::default()
    })
    .await;
    allocate(&provider, "default").await.unwrap();
    assert_eq!(script.lock().unwrap().resizes, vec![(4, 16 * GIB)]);
    server.abort();
}
