//! Interns living on cloud computers: the computer publishes read-only copies
//! (see `runtime::intern_snapshots`); people read them while it sleeps.
use super::*;
use zuse_protocol::interns::InternSnapshot;

// JSON escapes each byte of a 1 MiB text file to at most six bytes.
const FILE_BODY_BYTES: usize = 6 * 1024 * 1024 + 64 * 1024;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/cloud/workspaces/{id}/runtime/interns",
            post(publish).layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/zappers",
            post(publish).layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route("/v1/cloud/workspaces/{id}/interns", get(read))
        .route("/v1/cloud/workspaces/{id}/zappers", get(read))
        .route("/v1/cloud/workspaces/{id}/intern-calls", post(call))
        .route("/v1/cloud/workspaces/{id}/zapper-calls", post(call))
        .route(
            "/v1/cloud/workspaces/{id}/intern-calls/{command}",
            get(call_status),
        )
        .route(
            "/v1/cloud/workspaces/{id}/zapper-calls/{command}",
            get(call_status),
        )
        .route("/v1/cloud/intern-computers", get(computers))
        .route("/v1/cloud/zapper-computers", get(computers))
        .route(
            "/v1/cloud/intern-computers/{intern}",
            axum::routing::delete(remove_computer),
        )
        .route(
            "/v1/cloud/zapper-computers/{intern}",
            axum::routing::delete(remove_computer),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/interns/{intern}/files",
            post(files).layer(DefaultBodyLimit::max(FILE_BODY_BYTES)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/zappers/{intern}/files",
            post(files).layer(DefaultBodyLimit::max(FILE_BODY_BYTES)),
        )
}

#[derive(Deserialize)]
struct Publish {
    #[serde(alias = "zappers")]
    interns: Vec<InternSnapshot>,
}
async fn publish(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<Publish>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let body = body.map_err(|_| ApiError::bad_request("zapper_snapshot_invalid"))?;
    Ok(Json(
        runtime(&state)?
            .runtime_publish_interns(
                &id,
                runtime_bearer(&headers)?,
                body.0.interns,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn read(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Vec<InternSnapshot>>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?.workspace_interns(&id, &access).await?,
    ))
}
/// A call on the Intern living on computer `id`, relayed through its mailbox
/// (see `runtime::intern_calls`). Every client changes a cloud Intern this way.
async fn call(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::intern_relay::Request>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let body = body.map_err(|_| ApiError::bad_request("zapper_call_invalid"))?;
    let access = state.access(&headers, AccessKind::Content).await?;
    let result = runtime(&state)?
        .intern_call_submit(&id, &access, body.0, chrono::Utc::now().timestamp_millis())
        .await;
    if result
        .as_ref()
        .is_err_and(|error| error.code == zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATING)
    {
        state.gateway.nudge_runtime_update(&id);
    }
    Ok(Json(result?))
}
async fn call_status(
    State(state): State<AppState>,
    Path((id, command)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .intern_call_status(&id, &access, &command)
            .await?,
    ))
}
/// The caller's Intern computers, each keyed by its Intern. They are not
/// chats: chat lists (`GET /v1/cloud/workspaces`) always leave them out.
async fn computers(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        json!({"zapperComputers": state.store.intern_computers(&access).await?}),
    ))
}
/// Deleting a cloud Intern deletes its computer, where it lives. An Intern
/// with no computer left is already deleted, so a repeat succeeds too.
async fn remove_computer(
    State(state): State<AppState>,
    Path(intern): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if intern.is_empty() || intern.len() > 256 || intern.chars().any(char::is_control) {
        return Err(ApiError::bad_request("invalid_zapper_id"));
    }
    let access = state.access(&headers, AccessKind::Content).await?;
    let Some(entry) = state.store.intern_computer(&access, &intern).await? else {
        // Its computer is gone; threads it left behind still go.
        let threads = state
            .store
            .intern_thread_computers(&access, &intern, None)
            .await?;
        if !threads.is_empty() {
            delete_threads(&state, &access, threads).await?;
        }
        return Ok(
            Json(json!({"zapperId": intern, "workspaceId": null, "deleted": true})).into_response(),
        );
    };
    // Teammates may talk to a team Intern; only its owner deletes it.
    if entry["owned"] != true {
        return Err(ApiError::forbidden("zapper_owner_required"));
    }
    let id = entry["workspace"]["workspaceId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let control = runtime(&state)?;
    let now = chrono::Utc::now().timestamp_millis();
    // Its threads' computers go first, while their link still names them.
    let threads = state
        .store
        .intern_thread_computers(&access, &intern, Some(&id))
        .await?;
    delete_threads(&state, &access, threads).await?;
    control
        .delete_workspace(&id, &access, Some(&format!("zapper-delete-{intern}")), now)
        .await?;
    let event = crate::audit::Event::new("computer.delete").target(&id);
    crate::audit::record(&state, &access, event).await;
    Ok((
        [("x-zuse-reconcile-cloud-workspace", id.clone())],
        Json(json!({"zapperId": intern, "workspaceId": id, "deleted": true})),
    )
        .into_response())
}
/// Delete the computers running a deleted Intern's threads. Each delete is
/// idempotent under its own command, so a retried Intern delete finishes
/// what a failed one started.
async fn delete_threads(
    state: &AppState,
    access: &crate::access::Access,
    threads: Vec<String>,
) -> Result<(), ApiError> {
    let control = runtime(state)?;
    let now = chrono::Utc::now().timestamp_millis();
    for thread in threads {
        control
            .delete_workspace(
                &thread,
                access,
                Some(&format!("zapper-thread-delete-{thread}")),
                now,
            )
            .await?;
    }
    Ok(())
}
/// An Intern's files on Drive; see `runtime::intern_files`.
async fn files(
    State(state): State<AppState>,
    Path((id, intern)): Path<(String, String)>,
    headers: HeaderMap,
    body: Result<Json<crate::runtime::intern_files::Request>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let body = body.map_err(|_| ApiError::bad_request("zapper_file_invalid"))?;
    Ok(Json(
        runtime(&state)?
            .runtime_intern_files(
                &id,
                runtime_bearer(&headers)?,
                &intern,
                body.0,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt as _;

    struct Identity;
    #[async_trait::async_trait]
    impl crate::auth::Identity for Identity {
        async fn verify(&self, token: &str) -> Result<crate::auth::Principal, ApiError> {
            Ok(crate::auth::Principal {
                account_id: token.into(),
            })
        }
        async fn membership(&self, _: &str, _: &str) -> Result<crate::auth::Membership, ApiError> {
            Err(ApiError::forbidden("test_no_teams"))
        }
    }

    /// Deleting a cloud Intern deletes the computer it owns, found by the
    /// Intern; once the computer is gone the delete still succeeds.
    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL"]
    async fn deleting_a_cloud_intern_deletes_its_computer_once() {
        let (store, admin, schema) = crate::store::intern_computer_tests::fixture().await;
        sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,state,idempotency_key,request_config) VALUES('w1','alice','ready','zapper:captain',$1)")
            .bind(json!({"computerPurpose": "zapper", "zapperLaunch": {"zapperId": "captain"}}))
            .execute(&store.pool)
            .await
            .unwrap();
        let state = AppState {
            store,
            identity: Arc::new(Identity),
            organizations_enabled: false,
            runtime: None,
            gateway: Arc::new(crate::gateway::Hub::default()),
        };
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer alice".parse().unwrap());
        let Json(listed) = computers(State(state.clone()), headers.clone())
            .await
            .unwrap();
        assert_eq!(listed["zapperComputers"][0]["zapperId"], "captain");
        // Its computer is found by the Intern and sent to the delete path
        // (no runtime here, so that path refuses).
        let error = remove_computer(
            State(state.clone()),
            Path("captain".into()),
            headers.clone(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "cloud_runtime_disabled");
        // Someone else's Intern, or one already gone, has nothing to delete.
        let mut bob = HeaderMap::new();
        bob.insert("authorization", "Bearer bob".parse().unwrap());
        assert!(
            remove_computer(State(state.clone()), Path("captain".into()), bob)
                .await
                .is_ok()
        );
        sqlx::query("UPDATE api_cloud_workspaces SET state='deleted',idempotency_key='deleted:w1',request_config='{}'")
            .execute(&state.store.pool)
            .await
            .unwrap();
        let response = remove_computer(State(state.clone()), Path("captain".into()), headers)
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn file_body_accepts_supported_text_with_maximum_json_escaping() {
        let router = Router::new().route(
            "/",
            post(|Json(_): Json<crate::runtime::intern_files::Request>| async { "accepted" })
                .layer(DefaultBodyLimit::max(FILE_BODY_BYTES)),
        );
        let body = serde_json::to_vec(&json!({
            "op": "write", "commandId": "migration", "path": "NOTES.md",
            "content": "\u{1}".repeat(1024 * 1024), "expectedVersion": 0
        }))
        .unwrap();
        assert!(body.len() > 2 * 1024 * 1024);
        let response = router
            .oneshot(
                Request::post("/")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
    }
}
