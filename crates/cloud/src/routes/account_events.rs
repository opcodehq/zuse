//! Authenticated account event connection. Tickets never enter URLs and are
//! consumed once. Every replay is filtered through current workspace permissions.
use super::*;
use crate::{
    access::Scope,
    events::{
        hub::{DeviceLease, Hub as EventHub, PROTOCOL},
        tickets::Pending,
    },
};
use axum::extract::ws::{Message, WebSocket};
use futures::SinkExt;
use std::{collections::HashSet, time::Duration};
use tokio::sync::OwnedSemaphorePermit;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct TicketRequest {
    device_id: uuid::Uuid,
    cursor: Option<String>,
    /// Newer event kinds the client handles (see `tickets::OPT_IN_KINDS`).
    #[serde(default)]
    hint_kinds: Vec<String>,
}
/// Whether a socket receives an event of this kind. Kinds added after the
/// original allow-list reach only sockets that opted in.
fn delivered(kind: &str, hints: &[&str]) -> bool {
    !crate::events::tickets::OPT_IN_KINDS.contains(&kind) || hints.contains(&kind)
}
pub(super) async fn ticket(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<TicketRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let hub = state
        .store
        .events
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("account_events_disabled"))?;
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .map(|(_, v)| v)
        .ok_or_else(|| ApiError::unauthorized("missing_bearer"))?;
    if let Some(cursor) = &body.cursor {
        hub.cursors
            .decode(&access.actor.account_id, &access.owner_id, cursor, now())?;
    }
    let organization = match access.scope {
        Scope::Personal => None,
        Scope::Organization { organization_id } => Some(organization_id),
    };
    let ticket = hub
        .tickets
        .issue_with_hints(
            bearer.to_owned(),
            access.actor.account_id,
            access.owner_id,
            organization,
            body.device_id,
            body.cursor,
            crate::events::tickets::opt_in(&body.hint_kinds),
        )
        .await?;
    Ok(Json(
        json!({"protocol":PROTOCOL,"ticket":ticket,"expiresInMs":20000}),
    ))
}
pub(super) async fn upgrade(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    origins: Arc<Vec<HeaderValue>>,
) -> Result<Response, ApiError> {
    if headers
        .get(header::ORIGIN)
        .is_some_and(|origin| !origins.contains(origin))
    {
        return Err(ApiError::forbidden("account_event_origin_rejected"));
    }
    let values: Vec<_> = headers
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .collect();
    if values.len() != 2 || values[0] != PROTOCOL {
        return Err(ApiError::unauthorized("account_event_ticket_rejected"));
    }
    let hub = state
        .store
        .events
        .clone()
        .ok_or_else(|| ApiError::unavailable("account_events_disabled"))?;
    let pending = hub
        .tickets
        .take(
            values[1]
                .strip_prefix("auth.")
                .ok_or_else(|| ApiError::unauthorized("account_event_ticket_rejected"))?,
        )
        .await?;
    // Consume and recheck before switching protocols, including membership and
    // native GitHub enrollment. A ticket is not a durable authorization grant.
    authorize(&state, &pending).await?;
    // Capacity is spent only by an authenticated ticket holder. Take the shared
    // permit before claiming the device, so a full pool never closes this
    // device's existing socket; the per-account cap then bounds its share.
    let permit = hub
        .capacity
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::unavailable("account_event_capacity"))?;
    let lease = hub.devices.claim(&pending.actor, pending.device_id)?;
    Ok(ws
        .protocols([PROTOCOL])
        .max_message_size(8192)
        .max_frame_size(8192)
        .on_upgrade(move |socket| serve(state, hub, pending, socket, (lease, permit))))
}
/// How often an open connection with nothing to send checks its viewer's access
/// and asks whether an event passed it by. Every event and every request is
/// checked by itself, so this only closes a connection that is no longer
/// allowed. Its room tells it of every event this process dispatched; the
/// question finds one that another process did.
const RECHECK: Duration = Duration::from_secs(60);
/// Whether an event came after these positions (EGRESS-15).
async fn missed(
    hub: &EventHub,
    p: &Pending,
    position: i64,
    personal: Option<i64>,
) -> Result<bool, ApiError> {
    if hub.events.latest(&p.owner).await? != position {
        return Ok(true);
    }
    Ok(match personal {
        Some(position) => hub.events.latest(&p.actor).await? != position,
        None => false,
    })
}
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
async fn authorize(state: &AppState, p: &Pending) -> Result<Access, ApiError> {
    // Signature/expiry is checked on every batch. Organization authority coalesces
    // bounded fresh membership checks across this device's tasks and event feed.
    let actor = state.identity.verify(p.bearer.as_str()).await?;
    if actor.account_id != p.actor {
        return Err(ApiError::forbidden("account_event_scope_changed"));
    }
    if p.organization.is_some() {
        if let Some(control) = state
            .runtime
            .as_ref()
            .filter(|r| r.scope_authority_configured())
        {
            let access = control.scope_actor(&p.owner, &p.actor).await?;
            if access.owner_id != p.owner {
                return Err(ApiError::forbidden("account_event_scope_changed"));
            }
            return Ok(access);
        }
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", p.bearer.as_str()))
            .map_err(|_| ApiError::unauthorized("account_event_ticket_rejected"))?,
    );
    if let Some(org) = &p.organization {
        headers.insert(
            "x-zuse-workspace",
            HeaderValue::from_str(&format!("organization:{org}"))
                .map_err(|_| ApiError::forbidden("workspace_access_denied"))?,
        );
    }
    let access = state.access(&headers, AccessKind::Content).await?;
    if access.actor.account_id != p.actor || access.owner_id != p.owner {
        return Err(ApiError::forbidden("account_event_scope_changed"));
    }
    Ok(access)
}
async fn send(socket: &mut WebSocket, value: Value) -> Result<(), ApiError> {
    let bytes = serde_json::to_string(&value)
        .map_err(|_| ApiError::unavailable("account_event_encoding"))?;
    if bytes.len() > 1024 * 1024 {
        return Err(ApiError::unavailable("account_event_batch_too_large"));
    }
    tokio::time::timeout(
        Duration::from_secs(10),
        socket.send(Message::Text(bytes.into())),
    )
    .await
    .map_err(|_| ApiError::unavailable("account_event_backpressure"))?
    .map_err(|_| ApiError::unavailable("account_event_disconnected"))
}
/// What an app says on its open connection.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Said {
    Ack {
        cursor: String,
    },
    /// The same person's sign-in, renewed. Without it the connection ends when
    /// the old one does, and the app reads everything again on the next.
    Renew {
        token: String,
    },
}
/// Go on with the renewed sign-in, if it is the same person's. Workspace
/// access is checked against it from the next check on.
async fn renew(state: &AppState, p: &mut Pending, token: String) -> Result<(), ApiError> {
    let token = zeroize::Zeroizing::new(token);
    let actor = state.identity.verify(token.as_str()).await?;
    if actor.account_id != p.actor {
        return Err(ApiError::forbidden("account_event_scope_changed"));
    }
    p.bearer = token;
    Ok(())
}
async fn acknowledge(
    state: &AppState,
    p: &mut Pending,
    socket: &mut WebSocket,
    cursor: &str,
) -> Result<(), ApiError> {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match socket.recv().await {
                Some(Ok(Message::Text(value))) => match serde_json::from_str(&value) {
                    Ok(Said::Ack { cursor: seen }) if seen == cursor => return Ok(()),
                    Ok(Said::Renew { token }) => renew(state, p, token).await?,
                    _ => return Err(ApiError::bad_request("invalid_account_event_ack")),
                },
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => return Err(ApiError::unavailable("account_event_disconnected")),
            }
        }
    })
    .await
    .map_err(|_| ApiError::unavailable("account_event_ack_timeout"))?
}
async fn visible(
    state: &AppState,
    access: &Access,
    ids: &[String],
) -> Result<HashSet<String>, ApiError> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let rows:Vec<(String,Value)>=sqlx::query_as(&format!("SELECT workspace_id,{} FROM api_cloud_workspaces WHERE account_id=$1 AND workspace_id=ANY($2)",crate::access::PERMISSION_CONFIG)).bind(&access.owner_id).bind(ids).fetch_all(&state.store.pool).await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, config)| {
            access
                .workspace_permission(&access.owner_id, &config)
                .is_ok()
                .then_some(id)
        })
        .collect())
}
/// Which of the `known` computers the viewer may still see, asked every
/// minute by every open app, so it reads nothing that did not change
/// (EGRESS-1). `None` when only an event can change the answer: a personal
/// account's computers are its owner's until one is deleted, which is one.
async fn still_visible(
    state: &AppState,
    access: &Access,
    known: &HashSet<String>,
) -> Result<Option<HashSet<String>>, ApiError> {
    if access.scope == Scope::Personal {
        return Ok(None);
    }
    let store = &state.store;
    let rows = store
        .account_computers
        .rows(&store.pool, &access.owner_id, Which::All)
        .await?;
    let mut permitted = permitted(access, &rows);
    permitted.retain(|id| known.contains(id));
    Ok(Some(permitted))
}
/// The computers of `rows` the viewer may see.
fn permitted(access: &Access, rows: &[Value]) -> HashSet<String> {
    rows.iter()
        .filter(|row| {
            access
                .workspace_permission(&access.owner_id, &row["request_config"])
                .is_ok()
        })
        .filter_map(|row| row["workspace_id"].as_str())
        .map(str::to_owned)
        .collect()
}
// The cursor is read before the computers: one created or deleted in between is
// in the events after it. An app fetches its lists again once told `ready` or
// `reset`, so it needs no word of one that went before then. The computers are
// those held in memory (EGRESS-1): every open app connects again each time its
// sign-in is renewed.
async fn baseline(
    state: &AppState,
    access: &Access,
    p: &Pending,
) -> Result<(i64, Option<i64>, HashSet<String>), ApiError> {
    let mut tx = state.store.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let latest:i64=sqlx::query_scalar("SELECT COALESCE((SELECT next_sequence-1 FROM zuse_rust_account_event_cursors WHERE owner_id=$1),0)").bind(&p.owner).fetch_one(&mut *tx).await?;
    let personal = if p.owner != p.actor {
        Some(sqlx::query_scalar::<_,i64>("SELECT COALESCE((SELECT next_sequence-1 FROM zuse_rust_account_event_cursors WHERE owner_id=$1),0)").bind(&p.actor).fetch_one(&mut *tx).await?)
    } else {
        None
    };
    tx.commit().await?;
    // Only a team needs them: which of its chats this viewer may see changes
    // without an event. A personal account's are its own until an event says
    // one is gone.
    if access.scope == Scope::Personal {
        return Ok((latest, personal, HashSet::new()));
    }
    let store = &state.store;
    let rows = store
        .account_computers
        .rows(&store.pool, &p.owner, Which::All)
        .await?;
    if rows.len() > 4096 {
        return Err(ApiError::conflict("account_event_scope_resync_required"));
    }
    let known = permitted(access, &rows);
    Ok((latest, personal, known))
}
fn checkpoint(
    hub: &EventHub,
    p: &Pending,
    position: i64,
    personal: Option<i64>,
) -> Result<String, ApiError> {
    hub.cursors
        .encode_pair(&p.actor, &p.owner, position, personal, now())
}
async fn serve(
    state: AppState,
    hub: Arc<EventHub>,
    mut p: Pending,
    mut socket: WebSocket,
    (mut lease, _permit): (DeviceLease, OwnedSemaphorePermit),
) {
    // A replaced socket leaves promptly, even while waiting for an ack, so it
    // releases its shared permit instead of holding it for the ack timeout.
    let mut superseded = lease.replaced.clone();
    let replaced = &mut lease.replaced;
    let room = hub.room(&p.owner).await;
    let mut changed = room.changed.subscribe();
    let personal_room = if p.owner != p.actor {
        Some(hub.room(&p.actor).await)
    } else {
        None
    };
    let mut personal_changed = personal_room.as_ref().map(|room| room.changed.subscribe());
    let work = async {
        let access = authorize(&state, &p).await?;
        let (latest, personal_latest, mut known) = baseline(&state, &access, &p).await?;
        let (mut position, mut personal) = match &p.cursor {
            Some(c) => {
                let (position, prior) = hub.cursors.decode_pair(&p.actor, &p.owner, c, now())?;
                (
                    position,
                    personal_latest.map(|latest| prior.unwrap_or(latest)),
                )
            }
            None => (latest, personal_latest),
        };
        let cursor = checkpoint(&hub, &p, position, personal)?;
        send(
            &mut socket,
            json!({"type":"ready","cursor":cursor,"revalidate":true}),
        )
        .await?;
        acknowledge(&state, &mut p, &mut socket, &cursor).await?;
        let mut recheck = tokio::time::interval(RECHECK);
        recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // The log is read when something was added to it, not on each check of
        // the viewer's access.
        let mut look = true;
        hub.wake();
        loop {
            if !look {
                look = tokio::select! {
                    _=changed.changed()=>true,
                    _=async{if let Some(changed)=&mut personal_changed{let _=changed.changed().await;}else{std::future::pending::<()>().await;}}=>true,
                    _=replaced.changed()=>return Err(ApiError::conflict("account_event_device_replaced")),
                    _=recheck.tick()=>{
                        let access=authorize(&state,&p).await?;
                        if let Some(allowed)=still_visible(&state,&access,&known).await?{
                            let revoked:Vec<_>=known.difference(&allowed).cloned().collect();
                            if !revoked.is_empty(){
                                let cursor=checkpoint(&hub,&p,position,personal)?;
                                send(&mut socket,json!({"type":"events","events":[],"revokedWorkspaceIds":revoked,"cursor":cursor,"hasMore":false})).await?;
                                acknowledge(&state,&mut p,&mut socket,&cursor).await?;known=allowed;
                            }
                        }
                        missed(&hub,&p,position,personal).await?
                    },
                    incoming=socket.recv()=>match incoming{
                        Some(Ok(Message::Ping(_)|Message::Pong(_)))=>false,
                        Some(Ok(Message::Text(value)))=>match serde_json::from_str(&value){
                            Ok(Said::Renew{token})=>{renew(&state,&mut p,token).await?;false},
                            _=>return Err(ApiError::unavailable("account_event_disconnected")),
                        },
                        _=>return Err(ApiError::unavailable("account_event_disconnected")),
                    }
                };
                continue;
            }
            let _ = *changed.borrow_and_update();
            if let Some(changed) = &mut personal_changed {
                let _ = *changed.borrow_and_update();
            }
            let (replay, personal_replay) =
                tokio::try_join!(hub.events.replay_limit(&p.owner, position, 64), async {
                    match personal {
                        Some(position) => hub.events.replay_limit(&p.actor, position, 64).await,
                        None => Ok(crate::events::store::Replay {
                            events: vec![],
                            latest: 0,
                            reset_required: false,
                        }),
                    }
                })?;
            if replay.reset_required || personal_replay.reset_required {
                let access = authorize(&state, &p).await?;
                let (latest, personal_latest, baseline) = baseline(&state, &access, &p).await?;
                let cursor = checkpoint(&hub, &p, latest, personal_latest)?;
                send(
                    &mut socket,
                    json!({"type":"reset","cursor":cursor,"cacheRevoked":true}),
                )
                .await?;
                acknowledge(&state, &mut p, &mut socket, &cursor).await?;
                position = latest;
                personal = personal_latest;
                known = baseline;
            } else if !replay.events.is_empty() || !personal_replay.events.is_empty() {
                let access = authorize(&state, &p).await?;
                let ids: Vec<String> = replay
                    .events
                    .iter()
                    .filter_map(|e| e.workspace_id.clone())
                    .collect();
                let allowed = visible(&state, &access, &ids).await?;
                let mut events = Vec::new();
                let mut revoked = Vec::new();
                for (source, owner) in [
                    (&replay.events, &p.owner),
                    (&personal_replay.events, &p.actor),
                ] {
                    for event in source {
                        if !delivered(&event.kind, &p.hints) {
                            continue;
                        }
                        // Hints queued before PR ownership carried a computer
                        // cannot prove the viewer has access to the owning chat.
                        if p.organization.is_some()
                            && event.kind == "pull-request"
                            && event.workspace_id.is_none()
                        {
                            continue;
                        }
                        // Organization context may use an explicitly selected personal
                        // connection. Its private tasks/history never enter this feed.
                        if owner != &p.owner
                            && !matches!(
                                event.kind.as_str(),
                                "connection" | "authentication" | "github"
                            )
                        {
                            continue;
                        }
                        if event.payload["actorId"]
                            .as_str()
                            .is_some_and(|actor| actor != p.actor)
                        {
                            continue;
                        }
                        if let Some(id) = &event.workspace_id {
                            if !allowed.contains(id) {
                                if known.remove(id) || access.scope == Scope::Personal {
                                    revoked.push(id.clone());
                                }
                                continue;
                            }
                            known.insert(id.clone());
                        }
                        events.push(json!({"kind":event.kind,"ownerId":owner,"resourceId":event.resource_id,"workspaceId":event.workspace_id,"payload":event.payload,"createdAt":event.created_at}));
                    }
                }
                let next = replay.events.last().map_or(position, |e| e.sequence);
                let personal_next = personal
                    .map(|prior| personal_replay.events.last().map_or(prior, |e| e.sequence));
                let has_more = next < replay.latest
                    || personal_next.is_some_and(|n| n < personal_replay.latest);
                let cursor = checkpoint(&hub, &p, next, personal_next)?;
                send(&mut socket,json!({"type":"events","events":events,"revokedWorkspaceIds":revoked,"cursor":cursor,"hasMore":has_more})).await?;
                acknowledge(&state, &mut p, &mut socket, &cursor).await?;
                position = next;
                personal = personal_next;
                if known.len() > 4096 {
                    return Err(ApiError::conflict("account_event_scope_resync_required"));
                }
                if has_more {
                    continue;
                }
            }
            look = false;
        }
    };
    let result: Result<(), ApiError> = tokio::select! {
        result = work => result,
        _ = superseded.wait_for(|replaced| *replaced) => {
            Err(ApiError::conflict("account_event_device_replaced"))
        }
    };
    if let Err(error) = result {
        let clear = error.status == StatusCode::FORBIDDEN
            || error.status == StatusCode::UNAUTHORIZED
            || error.code == "account_event_scope_resync_required";
        let _=send(&mut socket,json!({"type":"error","code":error.code,"status":error.status.as_u16(),"cacheRevoked":clear})).await;
    }
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
    drop(lease);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn newer_hint_kinds_reach_only_sockets_that_asked_for_them() {
        for kind in [
            "workspace",
            "conversation",
            "environment",
            "task-command-queue",
        ] {
            assert!(delivered(kind, &[]));
        }
        assert!(!delivered("billing", &[]));
        assert!(!delivered("machine-image", &["billing"]));
        assert!(delivered("machine-image", &["machine-image", "billing"]));
        // Desktop apps from before computer-request hints reject that kind.
        assert!(!delivered(
            "computer-request",
            &["machine-image", "billing"]
        ));
        assert!(delivered("computer-request", &["computer-request"]));
        // Pull request hints likewise only reach apps that ask for them.
        assert!(!delivered("pull-request", &["computer-request"]));
        assert!(delivered("pull-request", &["pull-request"]));
        let legacy: TicketRequest =
            serde_json::from_value(json!({"deviceId":uuid::Uuid::nil(),"cursor":null})).unwrap();
        assert!(legacy.hint_kinds.is_empty());
        let current: TicketRequest = serde_json::from_value(
            json!({"deviceId":uuid::Uuid::nil(),"hintKinds":["billing","future-kind"]}),
        )
        .unwrap();
        assert_eq!(
            crate::events::tickets::opt_in(&current.hint_kinds),
            vec!["billing"]
        );
    }
}
