//! A renewal while the first request of an Intern's turn is on its way: the
//! read of the Intern's files (`runtime/zappers/{intern}/files`, `snapshot`).
use super::*;
use crate::interns::DriveFiles;
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use std::sync::{Arc, Mutex};
use tokio::sync::{Notify, watch};
use zuse_engine::interns::RemoteFiles as _;

/// Takes one credential at a time, like the real server.
struct Server {
    current: Mutex<String>,
    /// Credentials the file reads carried, in order.
    reads: Mutex<Vec<String>>,
    renewals: Mutex<usize>,
    /// Hold the first read until `go`, after telling `arrived`.
    hold: bool,
    arrived: Notify,
    go: Notify,
    /// Answer the renewal only once a read was refused.
    answer_late: bool,
    refused: Notify,
}
impl Server {
    fn takes(&self, credential: &str) -> bool {
        *self.current.lock().unwrap() == credential
    }
    fn reads(&self) -> Vec<String> {
        self.reads.lock().unwrap().clone()
    }
}
fn bearer(headers: &HeaderMap) -> String {
    let all: Vec<_> = headers.get_all("authorization").iter().collect();
    assert_eq!(all.len(), 1, "one credential per request");
    all[0].to_str().unwrap()["Bearer ".len()..].to_owned()
}
fn fenced() -> (StatusCode, Json<Value>) {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error":"workspace_runtime_fenced"})),
    )
}
async fn files(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    assert_eq!(body["op"], "snapshot");
    let credential = bearer(&headers);
    let first = {
        let mut reads = server.reads.lock().unwrap();
        reads.push(credential.clone());
        reads.len() == 1
    };
    if server.hold && first {
        server.arrived.notify_one();
        server.go.notified().await;
    }
    if !server.takes(&credential) {
        server.refused.notify_one();
        return fenced();
    }
    (StatusCode::OK, Json(json!({"files":[],"otherFileCount":3})))
}
async fn renew(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let count = {
        let mut renewals = server.renewals.lock().unwrap();
        *renewals += 1;
        *renewals
    };
    if !server.takes(&bearer(&headers)) {
        return fenced();
    }
    let next = format!("renewed-{count}");
    *server.current.lock().unwrap() = next.clone();
    if server.answer_late {
        server.go.notify_one();
        server.refused.notified().await;
    }
    (
        StatusCode::OK,
        Json(
            json!({"workspaceId":"workspace-original","requestId":body["requestId"],"generation":2,"gatewayEpoch":3,"runtimeCredential":next,"expiresAt":now_ms()+900_000}),
        ),
    )
}
struct Computer {
    server: Arc<Server>,
    origin: String,
    authority: Authority,
    identity: Identity,
    _root: tempfile::TempDir,
}
async fn computer(hold: bool, answer_late: bool) -> Computer {
    let server = Arc::new(Server {
        current: Mutex::new("old-bearer".into()),
        reads: Default::default(),
        renewals: Default::default(),
        hold,
        arrived: Notify::new(),
        go: Notify::new(),
        answer_late,
        refused: Notify::new(),
    });
    let app = Router::new()
        .route(
            "/v1/cloud/workspaces/workspace-original/runtime/zappers/release/files",
            post(files),
        )
        .route(
            "/v1/cloud/workspaces/workspace-original/runtime/credentials/renew",
            post(renew),
        )
        .with_state(server.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let root = tempfile::tempdir().unwrap();
    Computer {
        server,
        authority: Authority::new(&origin).unwrap(),
        origin,
        identity: crate::identity::enrolled(root.path()),
        _root: root,
    }
}
/// What the start of an Intern's turn reads, with the credential of `boot`.
fn read(
    authority: &Authority,
    boot: &CloudRuntimeBootstrap,
) -> tokio::task::JoinHandle<Result<usize>> {
    let (_updates, credentials) = watch::channel(boot.clone());
    let drive = DriveFiles::new(authority.clone(), credentials);
    tokio::task::spawn_blocking(move || Ok(drive.snapshot("release")?.1))
}
fn is_fenced(result: Result<usize>) {
    let error = result.unwrap_err();
    assert_eq!(
        error.downcast_ref::<Failure>().unwrap().code,
        "workspace_runtime_fenced"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turns_file_read_survives_a_renewal_that_lands_while_it_is_on_its_way() {
    let mut c = computer(true, false).await;
    let reading = read(&c.authority, c.identity.bootstrap().unwrap());
    c.server.arrived.notified().await;
    c.authority.renew(&mut c.identity).await.unwrap();
    c.server.go.notify_one();
    assert_eq!(reading.await.unwrap().unwrap(), 3);
    assert_eq!(c.server.reads(), ["old-bearer", "renewed-1"]);
}

/// The server has renewed, the computer does not know the new credential yet.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_refused_before_the_renewal_answers_waits_for_the_new_credential() {
    let mut c = computer(true, true).await;
    let reading = read(&c.authority, c.identity.bootstrap().unwrap());
    c.server.arrived.notified().await;
    c.authority.renew(&mut c.identity).await.unwrap();
    assert_eq!(reading.await.unwrap().unwrap(), 3);
    assert_eq!(c.server.reads(), ["old-bearer", "renewed-1"]);
}

/// Replaced, recreated, archived, revoked or taken over: the server takes
/// neither credential, and the computer asks no third time.
#[tokio::test(flavor = "multi_thread")]
async fn a_computer_the_server_refuses_stays_refused_after_one_repeat() {
    let mut c = computer(false, false).await;
    let before = c.identity.bootstrap().unwrap().clone();
    c.authority.renew(&mut c.identity).await.unwrap();
    *c.server.current.lock().unwrap() = "another computer".into();
    is_fenced(read(&c.authority, &before).await.unwrap());
    assert_eq!(c.server.reads(), ["old-bearer", "renewed-1"]);
    // With the current credential there is nothing to repeat with.
    is_fenced(
        read(&c.authority, c.identity.bootstrap().unwrap())
            .await
            .unwrap(),
    );
    assert_eq!(c.server.reads().len(), 3);
    // Nor is a refused renewal repeated.
    assert!(c.authority.renew(&mut c.identity).await.is_err());
    assert_eq!(*c.server.renewals.lock().unwrap(), 2);
}

/// Renewal is what shuts out an older process of the same computer. That
/// process never hears of the new credential, so it has nothing to repeat with.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_process_of_the_computer_stays_shut_out() {
    let mut c = computer(false, false).await;
    let older = Authority::new(&c.origin).unwrap();
    let before = c.identity.bootstrap().unwrap().clone();
    c.authority.renew(&mut c.identity).await.unwrap();
    is_fenced(read(&older, &before).await.unwrap());
    assert_eq!(c.server.reads(), ["old-bearer"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_credential_just_renewed_is_repeated() {
    let mut c = computer(false, false).await;
    let before = c.identity.bootstrap().unwrap().clone();
    c.authority.renew(&mut c.identity).await.unwrap();
    c.authority.renew(&mut c.identity).await.unwrap();
    is_fenced(read(&c.authority, &before).await.unwrap());
    assert_eq!(c.server.reads(), ["old-bearer"]);
}
