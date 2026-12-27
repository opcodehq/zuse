//! Real HTTP/WebSocket + isolated Postgres acceptance, no provider runtime.
use super::*;
use crate::events::hub::{Hub as EventHub, PROTOCOL};
use crate::{
    auth::{Identity, Membership, MembershipRole, Principal},
    crypto::MasterKey,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures::{SinkExt, StreamExt};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio_tungstenite::tungstenite::{Message as ClientMessage, client::IntoClientRequest};
struct Member {
    active: AtomicBool,
    /// The actor's first sign-in has run out.
    ended: AtomicBool,
}
#[async_trait::async_trait]
impl Identity for Member {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        let account = match token {
            "test-actor-token" if !self.ended.load(Ordering::SeqCst) => "actor",
            "test-renewed-token" => "actor",
            "test-observer-token" => "observer",
            _ => return Err(ApiError::unauthorized("test_token_rejected")),
        };
        Ok(Principal {
            account_id: account.into(),
        })
    }
    async fn membership(&self, actor: &str, org: &str) -> Result<Membership, ApiError> {
        if !self.active.load(Ordering::SeqCst)
            || !matches!(actor, "actor" | "observer")
            || org != "team"
        {
            return Err(ApiError::forbidden("test_member_departed"));
        }
        Ok(Membership {
            id: if actor == "actor" {
                "member"
            } else {
                "observer-member"
            }
            .into(),
            user_id: actor.into(),
            organization_id: org.into(),
            status: "active".into(),
            role: MembershipRole {
                slug: "member".into(),
            },
        })
    }
}
fn policy(creator: &str) -> Value {
    json!({"audience":"private","permission":"view","creatorSubject":creator,"creatorMembershipId":if creator=="actor"{"member"}else{"other"},"grants":[],"revision":1})
}
async fn frame<S>(socket: &mut tokio_tungstenite::WebSocketStream<S>) -> Value
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    loop {
        let message = tokio::time::timeout(Duration::from_secs(4), socket.next())
            .await
            .expect("bounded live socket wait")
            .expect("socket open")
            .expect("valid socket message");
        if let ClientMessage::Text(text) = message {
            let value: Value = serde_json::from_str(&text).unwrap();
            if value["type"] == "ready" {
                socket
                    .send(ClientMessage::Text(
                        json!({"type":"ack","cursor":value["cursor"]})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
                continue;
            }
            return value;
        }
    }
}
async fn new_ticket(
    http: &reqwest::Client,
    origin: &str,
    device: uuid::Uuid,
    cursor: Option<&str>,
) -> String {
    ticket_for(http, origin, device, cursor, "test-actor-token").await
}

async fn ticket_for(
    http: &reqwest::Client,
    origin: &str,
    device: uuid::Uuid,
    cursor: Option<&str>,
    token: &str,
) -> String {
    let response = http
        .post(format!("{origin}/v1/cloud/events/ticket"))
        .bearer_auth(token)
        .header("x-zuse-workspace", "organization:team")
        .json(&json!({"deviceId":device,"cursor":cursor,"hintKinds":["pull-request"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.json::<Value>().await.unwrap()["ticket"]
        .as_str()
        .unwrap()
        .to_owned()
}
fn socket_request(origin: &str, ticket: &str) -> tokio_tungstenite::tungstenite::http::Request<()> {
    let mut request = origin
        .replace("http://", "ws://")
        .into_client_request()
        .unwrap();
    *request.uri_mut() = format!("{}/v1/cloud/events", origin.replace("http://", "ws://"))
        .parse()
        .unwrap();
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        format!("{PROTOCOL}, auth.{ticket}").parse().unwrap(),
    );
    request
}
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn real_account_socket_replays_scoped_events_and_revokes_private_history_without_compute() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("explicit isolated PostgreSQL");
    let parsed = reqwest::Url::parse(&url).unwrap();
    assert!(matches!(
        parsed.host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("account_socket_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let search = schema.clone();
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .after_connect(move |connection, _| {
            let search = search.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={search}"))
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY,account_id text NOT NULL,request_config jsonb NOT NULL,state text DEFAULT 'ready',desired_state text DEFAULT 'ready',runtime_state text DEFAULT 'ready',status_code text DEFAULT 'ready',revision bigint DEFAULT 1,created_at bigint NOT NULL DEFAULT 1,deletion_tombstone_expires_at bigint); CREATE TABLE cloud_agent_connections(owner_id text,connection_id text,state text,version bigint,account_label text,last_error_code text); CREATE TABLE cloud_auth_operations(owner_id text,actor_id text,operation_id text,state text,operation_ciphertext text,last_error_code text);").execute(&pool).await.unwrap();
    sqlx::raw_sql("CREATE TABLE cloud_environment_versions(owner_id text,project_id text,revision bigint); CREATE TABLE api_cloud_projects(project_id text,account_id text,state text,included boolean,configuration_digest text,last_error_code text); CREATE TABLE zuse_rust_github_operations(owner_id text,actor_id text,operation_id text,phase text); CREATE TABLE zuse_rust_github_users(actor_id text,state text,epoch bigint,version bigint); CREATE TABLE zuse_rust_github_installations(owner_id text,installation_id bigint,state text,revision bigint,allowed_repositories jsonb);").execute(&pool).await.unwrap();
    sqlx::raw_sql(crate::events::store::MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    let generic_hint = include_str!("../../migrations/0049_change_hints.sql")
        .split_once("CREATE OR REPLACE FUNCTION zuse_rust_change_hint_outbox()")
        .unwrap()
        .1
        .split_once("-- Machine image builds")
        .unwrap()
        .0;
    sqlx::raw_sql(&format!(
        "CREATE OR REPLACE FUNCTION zuse_rust_change_hint_outbox(){generic_hint}"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../../migrations/0059_pull_request_owners.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../../migrations/0083_scope_pull_request_hints.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    for (id, creator) in [("visible", "actor"), ("hidden", "someone-else")] {
        let mut sharing = policy(creator);
        if id == "visible" {
            sharing["grants"] = json!([{"membershipId":"observer-member","permission":"view"}]);
        }
        sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,request_config) VALUES($1,'organization:team',$2)").bind(id).bind(json!({"sharingPolicy":sharing,"secret":"must-never-be-an-event"})).execute(&pool).await.unwrap();
    }
    let hub = EventHub::start(
        pool.clone(),
        MasterKey::parse(&URL_SAFE_NO_PAD.encode([79; 32])).unwrap(),
        "https://staging.example.test".into(),
    )
    .await
    .unwrap();
    let identity = Arc::new(Member {
        active: AtomicBool::new(true),
        ended: AtomicBool::new(false),
    });
    let mut store = Store::from_pool(pool.clone());
    store.events = Some(hub.clone());
    let state = AppState {
        store,
        identity: identity.clone(),
        organizations_enabled: true,
        runtime: None,
        gateway: Arc::new(crate::gateway::Hub::default()),
    };
    let app = router(
        state,
        vec![HeaderValue::from_static("https://app.example.test")],
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let http = reqwest::Client::new();
    let device = uuid::Uuid::new_v4();
    let first_cursor = hub
        .cursors
        .encode(
            "actor",
            "organization:team",
            0,
            chrono::Utc::now().timestamp_millis(),
        )
        .unwrap();
    let ticket = new_ticket(&http, &origin, device, Some(&first_cursor)).await;
    // An unapproved browser cannot redeem the ticket, and this rejection happens
    // before consumption so the intended client can still redeem it.
    let mut wrong_origin = socket_request(&origin, &ticket);
    wrong_origin
        .headers_mut()
        .insert("Origin", "https://evil.example.test".parse().unwrap());
    assert!(
        tokio_tungstenite::connect_async(wrong_origin)
            .await
            .is_err()
    );
    let (mut socket, upgrade) = tokio_tungstenite::connect_async(socket_request(&origin, &ticket))
        .await
        .unwrap();
    assert_eq!(
        upgrade.headers().get("Sec-WebSocket-Protocol").unwrap(),
        PROTOCOL
    );
    assert!(
        tokio_tungstenite::connect_async(socket_request(&origin, &ticket))
            .await
            .is_err()
    );
    let first = frame(&mut socket).await;
    assert_eq!(first["type"], "events");
    assert_eq!(first["events"].as_array().unwrap().len(), 1);
    assert_eq!(first["events"][0]["resourceId"], "visible");
    assert!(!first.to_string().contains("someone-else"));
    assert!(!first.to_string().contains("must-never-be-an-event"));
    assert!(!first.to_string().contains("hidden"));
    let cursor = first["cursor"].as_str().unwrap().to_owned();
    socket
        .send(ClientMessage::Text(
            json!({"type":"ack","cursor":cursor}).to_string().into(),
        ))
        .await
        .unwrap();
    // The same physical org socket also sees its selected personal credential,
    // but no personal task or transcript metadata.
    let fresh_ticket = new_ticket(&http, &origin, uuid::Uuid::new_v4(), None).await;
    let (mut fresh, _) = tokio_tungstenite::connect_async(socket_request(&origin, &fresh_ticket))
        .await
        .unwrap();
    let ready = fresh.next().await.unwrap().unwrap().into_text().unwrap();
    let ready: Value = serde_json::from_str(&ready).unwrap();
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["revalidate"], true);
    fresh
        .send(ClientMessage::Text(
            json!({"type":"ack","cursor":ready["cursor"]})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), fresh.next())
            .await
            .is_err(),
        "fresh device must not replay old status batches"
    );
    let _ = fresh.close(None).await;
    let observer_ticket = ticket_for(
        &http,
        &origin,
        uuid::Uuid::new_v4(),
        None,
        "test-observer-token",
    )
    .await;
    let (mut observer, _) =
        tokio_tungstenite::connect_async(socket_request(&origin, &observer_ticket))
            .await
            .unwrap();
    let ready = observer.next().await.unwrap().unwrap().into_text().unwrap();
    let ready: Value = serde_json::from_str(&ready).unwrap();
    observer
        .send(ClientMessage::Text(
            json!({"type":"ack","cursor":ready["cursor"]})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();

    let mut owners = pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,payload,created_at)
                 VALUES('organization:team','pull-request','chat:legacy','{}'::jsonb,1)",
    )
    .execute(&mut *owners)
    .await
    .unwrap();
    sqlx::raw_sql("INSERT INTO zuse_rust_pull_request_owners
        (account_id,repository_id,number,installation_id,repository,actor_id,chat_key,claimed_by,claimed_at,url,state,workspace_id,updated_at)
        VALUES
        ('organization:team',123,1,456,'org/repo','actor','chat:visible','created',1,'https://example.test/1','open','visible',1),
        ('organization:team',123,2,456,'org/repo','someone-else','chat:hidden','created',1,'https://example.test/2','open','hidden',1)")
        .execute(&mut *owners).await.unwrap();
    owners.commit().await.unwrap();
    hub.wake();
    for client in [&mut socket, &mut observer] {
        let owners = frame(client).await;
        // A workspace update may be coalesced into the creator's batch.
        let events: Vec<_> = owners["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["kind"] == "pull-request")
            .collect();
        assert_eq!(events.len(), 1, "{owners}");
        assert_eq!(events[0]["workspaceId"], "visible", "{owners}");
        client
            .send(ClientMessage::Text(
                json!({"type":"ack","cursor":owners["cursor"]})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
    }

    sqlx::raw_sql(
        "INSERT INTO zuse_rust_pull_request_inbox
        (account_id,repository_id,number,event_id,payload,created_at)
        VALUES ('organization:team',123,1,'visible-event','sealed',2),
               ('organization:team',123,2,'private-event','sealed',2)",
    )
    .execute(&pool)
    .await
    .unwrap();
    hub.wake();
    for client in [&mut socket, &mut observer] {
        let events = frame(client).await;
        assert_eq!(events["events"].as_array().unwrap().len(), 1, "{events}");
        assert_eq!(events["events"][0]["kind"], "pull-request");
        assert_eq!(events["events"][0]["workspaceId"], "visible");
        assert_eq!(events["events"][0]["payload"], json!({}));
        client
            .send(ClientMessage::Text(
                json!({"type":"ack","cursor":events["cursor"]})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
    }
    let _ = observer.close(None).await;
    let mut personal_tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO cloud_agent_connections(owner_id,connection_id,state,version) VALUES('actor','personal-agent','connected',1)").execute(&mut *personal_tx).await.unwrap();
    sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,request_config) VALUES('personal-private','actor','{}')").execute(&mut *personal_tx).await.unwrap();
    personal_tx.commit().await.unwrap();
    hub.wake();
    let credential = frame(&mut socket).await;
    assert_eq!(credential["events"].as_array().unwrap().len(), 1);
    assert_eq!(credential["events"][0]["resourceId"], "personal-agent");
    assert_eq!(credential["events"][0]["ownerId"], "actor");
    assert!(!credential.to_string().contains("personal-private"));
    let cursor = credential["cursor"].as_str().unwrap().to_owned();
    socket
        .send(ClientMessage::Text(
            json!({"type":"ack","cursor":cursor}).to_string().into(),
        ))
        .await
        .unwrap();
    // The sign-in is renewed on the open connection, which goes on after the
    // old one ended.
    socket
        .send(ClientMessage::Text(
            json!({"type":"renew","token":"test-renewed-token"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    identity.ended.store(true, Ordering::SeqCst);
    sqlx::query("INSERT INTO cloud_agent_connections(owner_id,connection_id,state,version) VALUES('actor','after-renewal','connected',1)").execute(&pool).await.unwrap();
    hub.wake();
    let renewed = frame(&mut socket).await;
    assert_eq!(
        renewed["events"][0]["resourceId"], "after-renewal",
        "{renewed}"
    );
    let cursor = renewed["cursor"].as_str().unwrap().to_owned();
    socket
        .send(ClientMessage::Text(
            json!({"type":"ack","cursor":cursor}).to_string().into(),
        ))
        .await
        .unwrap();
    identity.ended.store(false, Ordering::SeqCst);
    // Another person's sign-in never takes a connection over.
    socket
        .send(ClientMessage::Text(
            json!({"type":"renew","token":"test-observer-token"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let refused = frame(&mut socket).await;
    assert_eq!(refused["type"], "error", "{refused}");
    assert_eq!(refused["code"], "account_event_scope_changed", "{refused}");
    let _ = socket.close(None).await;
    sqlx::query(
        "UPDATE api_cloud_workspaces SET state='sleeping',revision=2 WHERE workspace_id='visible'",
    )
    .execute(&pool)
    .await
    .unwrap();
    hub.wake();
    let ticket = new_ticket(&http, &origin, device, Some(&cursor)).await;
    let (mut resumed, _) = tokio_tungstenite::connect_async(socket_request(&origin, &ticket))
        .await
        .unwrap();
    let next = frame(&mut resumed).await;
    assert_eq!(next["events"].as_array().unwrap().len(), 1);
    assert_eq!(next["events"][0]["payload"]["revision"], 2);
    let cursor = next["cursor"].as_str().unwrap().to_owned();
    assert_ne!(cursor, first["cursor"]);
    resumed
        .send(ClientMessage::Text(
            json!({"type":"ack","cursor":cursor}).to_string().into(),
        ))
        .await
        .unwrap();
    sqlx::query(
        "UPDATE api_cloud_workspaces SET request_config=$1,revision=3 WHERE workspace_id='visible'",
    )
    .bind(json!({"sharingPolicy":policy("someone-else")}))
    .execute(&pool)
    .await
    .unwrap();
    hub.wake();
    let revoked = frame(&mut resumed).await;
    assert_eq!(revoked["events"], json!([]));
    assert_eq!(revoked["revokedWorkspaceIds"], json!(["visible"]));
    resumed
        .send(ClientMessage::Text(
            json!({"type":"ack","cursor":revoked["cursor"]})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    identity.active.store(false, Ordering::SeqCst);
    sqlx::query("UPDATE api_cloud_workspaces SET revision=4 WHERE workspace_id='visible'")
        .execute(&pool)
        .await
        .unwrap();
    hub.wake();
    let denied = frame(&mut resumed).await;
    assert_eq!(denied["type"], "error");
    assert_eq!(denied["cacheRevoked"], true);
    let _ = resumed.close(None).await;
    server.abort();
    let _ = server.await;
    drop(hub);
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
