use super::*;
use crate::providers::boxd_wire as wire;
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Path, State},
    http::{HeaderMap, Response},
    routing::post,
};
use prost::Message;
use std::{collections::HashMap, sync::Mutex};
#[derive(Default)]
struct Data {
    machines: HashMap<String, wire::MachineDetails>,
    snapshots: HashMap<String, wire::SnapshotInfo>,
    uploads: HashMap<(String, String), Vec<u8>>,
    stamps: HashMap<String, Value>,
    snapshot_stamps: HashMap<String, Value>,
    hygiene: HashMap<String, Value>,
    snapshot_hygiene: HashMap<String, Value>,
    stops: usize,
    initial_boots: HashMap<String, String>,
    creates: usize,
    captures: usize,
    setups: usize,
    deletes: usize,
    snapshot_deletes: usize,
    fault: String,
    corrupt: bool,
    revoke_during_load: bool,
    placement_revoked: bool,
    placement_checks: usize,
    expected: Value,
    preparation_plan: Option<PreparationPlan>,
    origin: String,
}
#[derive(Clone)]
struct Fixture(Arc<Mutex<Data>>);
fn frame(bytes: &[u8], trailer: bool) -> Vec<u8> {
    let mut out = vec![if trailer { 128 } else { 0 }];
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
    out
}
fn reply<M: Message>(value: &M) -> Response<Body> {
    let mut out = frame(&value.encode_to_vec(), false);
    out.extend(frame(b"grpc-status: 0\r\n", true));
    Response::builder()
        .header("content-type", "application/grpc-web+proto")
        .body(Body::from(out))
        .unwrap()
}
fn missing() -> Response<Body> {
    Response::builder()
        .header("content-type", "application/grpc-web+proto")
        .body(Body::from(frame(b"grpc-status: 5\r\n", true)))
        .unwrap()
}
fn lost() -> Response<Body> {
    Response::builder()
        .header("content-type", "application/grpc-web+proto")
        .body(Body::from(vec![0, 0, 0, 0, 255, 1]))
        .unwrap()
}
fn take_fault(data: &mut Data, name: &str) -> bool {
    if data.fault == name {
        data.fault.clear();
        true
    } else {
        false
    }
}
async fn exchange(Json(value): Json<Value>) -> Json<Value> {
    assert_eq!(value["api_key"], "fixture-project-cache-key");
    Json(
        json!({"token":"fixture-project-cache-session","expires_at":chrono::Utc::now().timestamp()+3600}),
    )
}
async fn rpc(
    State(f): State<Fixture>,
    Path(method): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    assert_eq!(
        headers["authorization"],
        "Bearer fixture-project-cache-session"
    );
    assert!(body.len() >= 5);
    let n = u32::from_be_bytes(body[1..5].try_into().unwrap()) as usize;
    let body = &body[5..5 + n];
    let mut data = f.0.lock().unwrap();
    match method.as_str() {
        "GetVm" => {
            let request = wire::MachineId::decode(body).unwrap();
            match data
                .machines
                .values()
                .find(|m| m.vm_id == request.vm_id || m.name == request.vm_id)
            {
                Some(m) => reply(m),
                None => missing(),
            }
        }
        "CreateVmFromSnapshot" => {
            let request = wire::CreateFromSnapshot::decode(body).unwrap();
            assert!(request.isolated);
            assert!(request.name.starts_with("pc-b-") || request.name.starts_with("pc-v-"));
            data.creates += 1;
            let id = format!("machine-{}", data.creates);
            let machine = wire::MachineDetails {
                vm_id: id.clone(),
                name: request.name.clone(),
                status: "running".into(),
                vcpu: 1,
                memory_bytes: 1024 * 1024 * 1024,
                created_at: 0,
                source_info: Some(wire::VmSource {
                    kind: "snapshot".into(),
                    name: request.snapshot.clone(),
                    version: 1,
                    id: request.snapshot.clone(),
                }),
            };
            if let Some(stamp) = data.snapshot_stamps.get(&request.snapshot).cloned() {
                let mut stamp = stamp;
                if data.corrupt {
                    stamp["receipt"]["runtimeSha256"] = json!("b".repeat(64));
                }
                data.stamps.insert(id.clone(), stamp);
                let ready = data.snapshot_hygiene[&request.snapshot].clone();
                data.hygiene.insert(id.clone(), ready);
            }
            data.machines.insert(id.clone(), machine);
            if take_fault(&mut data, "create") {
                return lost();
            }
            reply(&wire::CreatedMachine {
                vm_id: id,
                name: request.name,
                status: "running".into(),
            })
        }
        "UploadFile" => {
            let request = wire::UploadFile::decode(body).unwrap();
            assert!(request.path.starts_with("/opt/zuse/preparation/"));
            let n = request.data.len();
            data.uploads
                .insert((request.vm_id, request.path), request.data);
            reply(&wire::Uploaded {
                bytes_written: n as u64,
            })
        }
        "Exec" => {
            let request = wire::ExecChunk::decode(body).unwrap();
            assert!(!request.command.contains("fixture-project-cache-key"));
            assert!(!request.command.contains("fixture-project-cache-session"));
            let output = if request.command.contains("managed-base-fresh-boot.py") {
                use base64::Engine;
                let encoded = request
                    .command
                    .rsplit(' ')
                    .next()
                    .unwrap()
                    .trim_matches('\'');
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .unwrap();
                let binding: crate::managed_bases::bootstrap::Request =
                    serde_json::from_slice(&bytes).unwrap();
                assert_eq!(binding.source_machine_id, request.vm_id);
                let digest = binding.digest().unwrap();
                if let Some(prior) = data
                    .initial_boots
                    .insert(request.vm_id.clone(), digest.clone())
                {
                    assert_eq!(prior, digest)
                }
                let mut value = serde_json::to_value(binding).unwrap();
                value["status"] = json!("ready");
                value["requestSha256"] = json!(digest);
                value["unitStartSubmitted"] = json!(true);
                value["resident"] = json!({"residentPid":42,"residentStartTicks":10,"bootNonceSha256":"a".repeat(64),"ipcVerified":true,"unbound":true,"childAlive":false,"recoveryAlive":false});
                if take_fault(&mut data, "bootstrap") {
                    return lost();
                }
                value
            } else if request.command.contains("project-cache-capabilities") {
                json!({"version":1,"runtimeSha256":"a".repeat(64),"environmentCacheVersion":1,"secretFreeSourceBundleVersion":1,"retainedTaskStorageAbsentRequired":true,"credentialFreePreparationRequired":true,"preparationCaptureVersion":1})
            } else if request.command.contains("capture-project-cache") {
                assert!(!request.command.contains("legacy-builder"));
                if take_fault(&mut data, "capture-proof-read") {
                    return lost();
                }
                if let Some(ready) = data.hygiene.get(&request.vm_id) {
                    ready.clone()
                } else if request.command.ends_with(" --status") {
                    json!({"state":"not-started"})
                } else if data.fault == "unsupported-quiesce" {
                    json!({"state":"failed"})
                } else {
                    data.stops += 1;
                    let expected = &data.expected["receipt"];
                    let ready = json!({"state":"ready","receipt":{"version":1,"preparationCaptureVersion":1,"cacheKey":expected["cacheKey"],"operationId":expected["operationId"],"runtimeSha256":expected["runtimeSha256"],"preparedReceiptSha256":"d".repeat(64),"hygiene":{"operationId":expected["operationId"],"runtimeSha256":expected["runtimeSha256"],"atomicStopAcknowledged":true,"legacyBuilder":false,"runtimeDataAbsent":true,"originalResidentExited":true,"supervisorLockReleased":true,"enabledBootServiceRetained":true}}});
                    data.hygiene.insert(request.vm_id.clone(), ready.clone());
                    if take_fault(&mut data, "quiesce") {
                        return lost();
                    }
                    ready
                }
            } else if request.command.starts_with("python3 -I -c") {
                json!({"receipt":data.stamps.get(&request.vm_id),"intent":false,"failed":false})
            } else if request.command.contains("prepare-project-cache --plan") {
                let plan: Value = serde_json::from_slice(
                    data.uploads
                        .get(&(
                            request.vm_id.clone(),
                            "/opt/zuse/preparation/project-cache.json".into(),
                        ))
                        .unwrap(),
                )
                .unwrap();
                assert_eq!(
                    plan["sourceBundleSha256"],
                    data.expected["receipt"]["sourceBundleSha256"]
                );
                assert!(plan.get("agentConnectionId").is_none());
                assert!(plan.get("token").is_none());
                data.setups += 1;
                if take_fault(&mut data, "setup-failed") {
                    return reply(&wire::ExecChunk {
                        data: b"{}".to_vec(),
                        exit_code: 23,
                        ..Default::default()
                    });
                }
                let stamp = data.expected.clone();
                data.stamps.insert(request.vm_id.clone(), stamp);
                if take_fault(&mut data, "prepare") {
                    return lost();
                }
                json!({})
            } else {
                json!({})
            };
            reply(&wire::ExecChunk {
                data: serde_json::to_vec(&output).unwrap(),
                exit_code: 0,
                ..Default::default()
            })
        }
        "CreateSnapshot" => {
            let request = wire::CreateSnapshotRequest::decode(body).unwrap();
            assert!(request.name.starts_with("pc-s-"));
            assert_eq!(
                data.hygiene[&request.vm]["state"], "ready",
                "never snapshot before atomic clean capture barrier"
            );
            data.captures += 1;
            let id = format!("project-snapshot-{}", data.captures);
            let snapshot = wire::SnapshotInfo {
                snapshot_id: id.clone(),
                name: request.name.clone(),
                version: 1,
                status: "ready".into(),
                size_bytes: 100,
                updated_at: 0,
                vcpu: 1,
                memory_bytes: 1024 * 1024 * 1024,
                use_count: 0,
                created_at: 0,
            };
            let stamp = data.stamps[&request.vm].clone();
            data.snapshot_stamps.insert(id.clone(), stamp);
            let ready = data.hygiene[&request.vm].clone();
            data.snapshot_hygiene.insert(id.clone(), ready);
            data.snapshots.insert(id.clone(), snapshot);
            if take_fault(&mut data, "capture") {
                return lost();
            }
            reply(&wire::CreateSnapshotResponse {
                snapshot_id: id,
                name: request.name,
                version: 1,
                status: "ready".into(),
            })
        }
        "GetSnapshot" => {
            let request = wire::SnapshotRequest::decode(body).unwrap();
            if request.name == "base-artifact" {
                return reply(&wire::SnapshotResponse {
                    snapshot: Some(wire::SnapshotInfo {
                        snapshot_id: "base-artifact".into(),
                        name: "base-artifact".into(),
                        version: 1,
                        status: "ready".into(),
                        ..Default::default()
                    }),
                });
            }
            let snapshot = data
                .snapshots
                .values()
                .find(|s| s.snapshot_id == request.name || s.name == request.name)
                .cloned();
            reply(&wire::SnapshotResponse { snapshot })
        }
        "DestroyVm" => {
            let request = wire::MachineId::decode(body).unwrap();
            assert!(
                data.machines
                    .get(&request.vm_id)
                    .is_some_and(|m| m.name.starts_with("pc-b-")
                        || m.name.starts_with("pc-v-")
                        || (m.vm_id == "other-slot" && m.name == "held-task"))
            );
            data.deletes += 1;
            data.machines.remove(&request.vm_id);
            if take_fault(&mut data, "destroy") {
                return lost();
            }
            reply(&wire::Empty {})
        }
        "DeleteSnapshot" => {
            let request = wire::SnapshotRequest::decode(body).unwrap();
            assert_ne!(request.name, "base-artifact");
            data.snapshot_deletes += 1;
            data.snapshots.remove(&request.name);
            reply(&wire::Empty {})
        }
        other => panic!("unexpected provider method {other}"),
    }
}
struct Source(Arc<Mutex<Data>>);
#[async_trait]
impl Bundles for Source {
    async fn authorize_placement(&self, request: &Request) -> Result<(), ApiError> {
        assert_eq!(request.actor_id, "owner");
        let mut data = self.0.lock().unwrap();
        data.placement_checks += 1;
        if data.placement_revoked {
            return Err(ApiError::forbidden("fixture_source_authorization_revoked"));
        }
        Ok(())
    }

    async fn resolve(&self, request: &Request) -> Result<super::super::source::Bundle, ApiError> {
        let data = self.0.lock().unwrap();
        let plan = data.preparation_plan.as_ref().unwrap();
        assert_eq!(request.owner, plan.identity.owner_id);
        assert_eq!(request.project, plan.identity.project_id);
        Ok(super::super::source::Bundle {
            commit: plan.identity.source_commit.clone(),
            sha256: format!("{:x}", Sha256::digest(b"public-source-fixture")),
            bytes: b"public-source-fixture".to_vec(),
            dependency_inputs: plan.identity.dependency_inputs.clone(),
            recipe: plan.recipe.clone(),
            recipe_source: plan.identity.recipe_source.clone(),
        })
    }
    async fn load(&self, sha: &str, owner: &str, project: &str) -> Result<Vec<u8>, ApiError> {
        assert_eq!(owner, "owner");
        assert_eq!(project, "project");
        {
            let mut data = self.0.lock().unwrap();
            if data.revoke_during_load {
                data.placement_revoked = true;
            }
        }
        let bytes = b"public-source-fixture".to_vec();
        assert_eq!(sha, format!("{:x}", Sha256::digest(&bytes)));
        Ok(bytes)
    }
}
fn operation() -> Operation {
    let recipe = zuse_protocol::cloud_computers::EnvironmentRecipe::default();
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&recipe).unwrap()));
    Operation {
        operation_id: format!("cacheop_{}", uuid::Uuid::new_v4().simple()),
        request: Request {
            request_id: "request".into(),
            owner: "owner".into(),
            actor_id: "owner".into(),
            actor: Value::Null,
            project: "project".into(),
            environment_revision: 1,
            requested_ref: "main".into(),
            repository_identity: "github.com/example/project".into(),
        },
        plan: PreparationPlan {
            identity: CacheIdentity {
                version: 1,
                owner_id: "owner".into(),
                project_id: "project".into(),
                repository_identity: "github.com/example/project".into(),
                provider: zuse_protocol::cloud_computers::ProviderId::Boxd,
                architecture: "x86_64".into(),
                base_release_id: "release".into(),
                base_artifact_id: "base-artifact".into(),
                base_artifact_version: Some("1".into()),
                base_runtime_sha256: "a".repeat(64),
                recipe_source: "project".into(),
                recipe_digest: digest,
                source_commit: "c".repeat(40),
                dependency_inputs: Default::default(),
                staging_pilot_sha256: None,
            },
            recipe,
            base_artifact_binding: None,
            initial_runtime_bootstrap: Some(
                crate::managed_bases::bootstrap::InitialRuntimeBootstrap {
                    version: 1,
                    mode: "stopped-memory-snapshot-v1".into(),
                    runtime_sha256: "a".repeat(64),
                    supervisor_sha256: "b".repeat(64),
                    service_sha256: "c".repeat(64),
                    manifest_sha256: "d".repeat(64),
                    helper_sha256: "e".repeat(64),
                    runtime_update_helper_sha256: None,
                },
            ),
            source_bundle_sha256: format!("{:x}", Sha256::digest(b"public-source-fixture")),
        },
        phase: "allocate".into(),
        resources: json!({"effects":{},"provider":{}}),
    }
}
async fn fixture(
    op: &Operation,
    fault: &str,
) -> (BoxdPreparation, Fixture, tokio::task::JoinHandle<()>) {
    let f = Fixture(Arc::new(Mutex::new(Data {
        fault: fault.into(),
        expected: json!({"version":1,"identity":op.plan.identity,"receipt":expected(op).unwrap()}),
        preparation_plan: Some(op.plan.clone()),
        ..Default::default()
    })));
    let app = Router::new()
        .route(
            "/repos/example/project",
            axum::routing::get(|| async {
                Json(json!({"id":41,"private":false,"full_name":"example/project"}))
            }),
        )
        .route(
            "/repos/example/project/commits/{reference}",
            axum::routing::get(|| async { Json(json!({"sha":"c".repeat(40)})) }),
        )
        .route(
            "/repos/example/project/contents/.zuse/setup.json",
            axum::routing::get(|| async { axum::http::StatusCode::NOT_FOUND }),
        )
        .route("/token", post(exchange))
        .route("/boxd.api.v1.BoxdApi/{method}", post(rpc))
        .with_state(f.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    f.0.lock().unwrap().origin = format!("http://{addr}");
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let mut provider = Boxd::new(
        "fixture-project-cache-key".into(),
        Some("fixture-org".into()),
    )
    .unwrap();
    provider.set_test_endpoint(format!("http://{addr}"));
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused@127.0.0.1:1/unused")
        .unwrap();
    (
        BoxdPreparation::new(pool, Arc::new(provider), Arc::new(Source(f.0.clone()))),
        f,
        server,
    )
}
async fn tick(
    backend: &BoxdPreparation,
    op: &mut Operation,
) -> Result<Option<StepResult>, ApiError> {
    let phase = op.phase.clone();
    let mode = if op.resources["effects"][&phase]["requested"] == true {
        StepMode::Reconcile
    } else {
        StepMode::Begin
    };
    op.resources["effects"][&phase] = json!({"requested":true});
    let result = backend.step(op, mode).await?;
    match result {
        StepResult::Advance { phase, resources } => {
            op.phase = phase;
            op.resources["provider"] = resources;
            Ok(None)
        }
        StepResult::Pending(resources) => {
            op.resources["provider"] = resources;
            Ok(None)
        }
        value => Ok(Some(value)),
    }
}
#[tokio::test]
async fn revocation_during_object_loading_prevents_source_placement_and_cleans_original_builder() {
    let mut op = operation();
    let (backend, fixture, server) = fixture(&op, "").await;
    while op.phase != "prepare" {
        assert!(tick(&backend, &mut op).await.unwrap().is_none());
    }
    fixture.0.lock().unwrap().revoke_during_load = true;
    assert_eq!(
        tick(&backend, &mut op).await.err().unwrap().code,
        "fixture_source_authorization_revoked"
    );
    {
        let data = fixture.0.lock().unwrap();
        assert!(data.placement_checks > 0);
        assert!(
            data.uploads
                .keys()
                .all(|(_, path)| !path.starts_with("/opt/zuse/preparation/source"))
        );
        assert_eq!(data.setups, 0);
        assert_eq!(data.captures, 0);
    }
    op.phase = "cleanup".into();
    for _ in 0..12 {
        if op.phase == "complete" {
            break;
        }
        tick(&backend, &mut op).await.unwrap();
    }
    assert_eq!(op.phase, "complete");
    assert!(fixture.0.lock().unwrap().machines.is_empty());
    assert_eq!(fixture.0.lock().unwrap().snapshot_deletes, 0);
    server.abort();
}
