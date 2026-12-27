//! One account event socket per host app, shared by UI views and mirror discovery.
//! Frames are invalidations only. They never replay tools or wake a computer.
use super::*;
use futures::{SinkExt, StreamExt};
use std::{collections::HashSet, sync::Mutex};
use tokio::sync::{Notify, broadcast, watch};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use tokio_util::sync::CancellationToken;
use zuse_rpc::{RpcError, RpcReply};

const PROTOCOL: &str = "zuse.account-events.v1";
/// Event kinds every server sends. An event of any other kind (a newer
/// server's) is dropped from its batch; the rest of the batch still applies.
const KINDS: [&str; 8] = [
    "workspace",
    "conversation",
    "connection",
    "authentication",
    "github",
    "environment",
    "task-command-queue",
    "task-command-progress",
];
/// Newer kinds the server only sends when the ticket asks for them, so older
/// clients (which rejected a batch with an unknown kind) never receive them.
pub(crate) const HINT_KINDS: [&str; 4] = [
    "machine-image",
    "billing",
    "computer-request",
    "pull-request",
];
#[derive(Clone, PartialEq, Eq)]
struct Scope {
    actor: String,
    organization: Option<String>,
}
impl Scope {
    fn current(auth: &Auth) -> Option<Self> {
        Some(Self {
            actor: auth.user_id()?,
            organization: auth.state().org_id().map(str::to_owned),
        })
    }
    fn matches(&self, auth: &Auth) -> bool {
        Self::current(auth).as_ref() == Some(self)
    }
}
/// One feed per account scope. Profiles in one process (a personal profile and
/// a team profile) subscribe with different scopes; each keeps its own socket,
/// so one profile subscribing never closes another's feed.
#[derive(Default)]
pub(super) struct Manager {
    active: Mutex<Vec<(Scope, Arc<Feed>)>>,
}
pub(super) struct Feed {
    frames: broadcast::Sender<Value>,
    /// True while the socket is connected and delivering invalidations.
    /// Background readers poll only while this is false.
    live: watch::Sender<bool>,
    cancel: CancellationToken,
    retry: Notify,
}
impl Feed {
    pub(super) fn live(&self) -> watch::Receiver<bool> {
        self.live.subscribe()
    }
}
impl Drop for Feed {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
impl Manager {
    pub(super) fn subscribe(
        &self,
        api: Arc<CloudApi>,
        auth: Auth,
    ) -> Result<(Arc<Feed>, broadcast::Receiver<Value>)> {
        let feed = self.get(api, auth)?;
        let receiver = feed.frames.subscribe();
        Ok((feed, receiver))
    }
    fn get(&self, api: Arc<CloudApi>, auth: Auth) -> Result<Arc<Feed>> {
        let scope = Scope::current(&auth)
            .ok_or_else(|| anyhow::anyhow!("Sign in to access cloud events."))?;
        let mut active = self
            .active
            .lock()
            .map_err(|_| anyhow::anyhow!("Cloud event manager unavailable."))?;
        // A feed ends itself (cancels) once its scope stops matching the
        // signed-in account; forget ended feeds.
        active.retain(|(_, feed)| !feed.cancel.is_cancelled());
        if let Some((_, feed)) = active.iter().find(|(current, _)| current == &scope) {
            return Ok(feed.clone());
        }
        let feed = Arc::new(Feed {
            frames: broadcast::channel(256).0,
            live: watch::channel(false).0,
            cancel: CancellationToken::new(),
            retry: Notify::new(),
        });
        let weak = Arc::downgrade(&feed);
        let cancel = feed.cancel.clone();
        let run_scope = scope.clone();
        tokio::spawn(async move {
            run(api, auth, run_scope, weak, cancel).await;
        });
        active.push((scope, feed.clone()));
        Ok(feed)
    }
}
impl Drop for Manager {
    fn drop(&mut self) {
        if let Ok(active) = self.active.get_mut() {
            for (_, feed) in active.iter() {
                feed.cancel.cancel();
            }
        }
    }
}
fn envelope(scope: &Scope, value: Value) -> Value {
    json!({"accountId":scope.actor,"organizationId":scope.organization,"data":value})
}
pub async fn handle(auth: &Auth, params: Value) -> Result<RpcReply, RpcError> {
    let api = CloudApi::shared().map_err(|e| RpcError::Failed(e.to_string()))?;
    handle_with_api(auth, params, api).await
}
pub(crate) async fn handle_with_api(
    auth: &Auth,
    params: Value,
    api: Arc<CloudApi>,
) -> Result<RpcReply, RpcError> {
    let scope = Scope::current(auth)
        .ok_or_else(|| RpcError::Failed("Sign in to access cloud events.".into()))?;
    if params["expectedAccountId"].as_str() != Some(scope.actor.as_str())
        || params["expectedOrganizationId"].as_str() != scope.organization.as_deref()
    {
        return Err(RpcError::Failed(
            "The cloud account changed. Reopen this view.".into(),
        ));
    }
    let feed = api
        .account_events
        .get(api.clone(), auth.clone())
        .map_err(|e| RpcError::Failed(e.to_string()))?;
    let receiver = feed.frames.subscribe();
    feed.retry.notify_one();
    // `live` tells a view that joins an already connected feed (which will
    // not see another `connected`) that it can rely on invalidations.
    let live = *feed.live.borrow();
    let initial = envelope(
        &scope,
        json!({"type":"revalidate","cacheRevoked":false,"live":live}),
    );
    let stream = futures::stream::unfold(
        (feed, receiver, Some(initial), scope),
        |(feed, mut receiver, initial, scope)| async move {
            if let Some(initial) = initial {
                return Some((initial, (feed, receiver, None, scope)));
            }
            let frame = match receiver.recv().await {
                Ok(frame) => frame,
                Err(broadcast::error::RecvError::Lagged(_)) => envelope(
                    &scope,
                    json!({"type":"reset","cacheRevoked":true,"reason":"consumer_lagged"}),
                ),
                Err(broadcast::error::RecvError::Closed) => return None,
            };
            Some((frame, (feed, receiver, None, scope)))
        },
    )
    .boxed();
    Ok(RpcReply::Stream(stream))
}
/// How often a watched conversation is read while the feed is down.
const UNHEARD_READ: Duration = Duration::from_secs(10);
/// One item each time something on `workspace`'s computer may have changed:
/// an event that names it, or a moment from which events may have been
/// missed. While the feed is down, one every [`UNHEARD_READ`].
pub(crate) fn changes(
    api: &Arc<CloudApi>,
    auth: &Auth,
    workspace: &str,
) -> futures::stream::BoxStream<'static, ()> {
    let (api, auth, workspace) = (api.clone(), auth.clone(), workspace.to_owned());
    futures::stream::unfold(None, move |mut heard| {
        let (api, auth, workspace) = (api.clone(), auth.clone(), workspace.clone());
        async move {
            loop {
                let Some((feed, frames)) = &mut heard else {
                    // Signed out, or another account: asked again later.
                    match api.account_events.subscribe(api.clone(), auth.clone()) {
                        Ok(subscribed) => heard = Some(subscribed),
                        Err(_) => tokio::time::sleep(UNHEARD_READ).await,
                    }
                    return Some(((), heard));
                };
                let live = *feed.live().borrow();
                let frame = tokio::select! {
                    frame = frames.recv() => Some(frame),
                    () = tokio::time::sleep(UNHEARD_READ), if !live => None,
                };
                let mut closed = false;
                let about = match frame {
                    None => true,
                    Some(Ok(frame)) => match frame["data"]["type"].as_str() {
                        Some("events") => frame["data"]["events"].to_string().contains(&workspace),
                        Some("connected" | "reset" | "revalidate") => true,
                        _ => false,
                    },
                    Some(Err(broadcast::error::RecvError::Lagged(_))) => true,
                    Some(Err(broadcast::error::RecvError::Closed)) => {
                        closed = true;
                        true
                    }
                };
                if closed {
                    heard = None;
                }
                if about {
                    return Some(((), heard));
                }
            }
        }
    })
    .boxed()
}
fn publish(feed: &std::sync::Weak<Feed>, scope: &Scope, value: Value) {
    if let Some(feed) = feed.upgrade() {
        // `connected` is published only after the socket's checkpoint; every
        // other status frame means invalidations may be missed from here on.
        let live = match value["type"].as_str() {
            Some("connected" | "events") => Some(true),
            Some("reconnecting" | "disabled" | "closed" | "error") => Some(false),
            _ => None,
        };
        if let Some(live) = live {
            feed.live
                .send_if_modified(|current| std::mem::replace(current, live) != live);
        }
        let _ = feed.frames.send(envelope(scope, value));
    }
}
async fn run(
    api: Arc<CloudApi>,
    auth: Auth,
    scope: Scope,
    feed: std::sync::Weak<Feed>,
    cancel: CancellationToken,
) {
    let device = uuid::Uuid::new_v4();
    let mut cursor: Option<String> = None;
    let mut failures = 0u32;
    // Ask for the newer hint kinds until a server rejects the field.
    let mut hints = true;
    let mut changes = auth.watch_state();
    loop {
        if cancel.is_cancelled() || !scope.matches(&auth) {
            break;
        }
        let attempt = connect(
            &api,
            &auth,
            &scope,
            device,
            &mut cursor,
            hints,
            &feed,
            &cancel,
        );
        // A renewed sign-in changes the account too: only another person or
        // workspace ends the connection.
        let left = async { while changes.changed().await.is_ok() && scope.matches(&auth) {} };
        let result = tokio::select! {biased;
            _=cancel.cancelled()=>break,
            _=left=>break,
            result=attempt=>result,
        };
        if !scope.matches(&auth) {
            break;
        }
        match result {
            Ok(()) => failures = 0,
            Err(Failure::Legacy) if hints => {
                // A server from before hint kinds refuses the unknown field.
                hints = false;
                continue;
            }
            Err(Failure::Reset) => {
                cursor = None;
                apply_cache_effect(&api, &scope, CacheEffect::Catalog).await;
                publish(
                    &feed,
                    &scope,
                    json!({"type":"reset","cacheRevoked":true,"reason":"cursor_expired"}),
                );
                failures = failures.saturating_add(1);
            }
            Err(Failure::Denied) => {
                cursor = None;
                apply_cache_effect(&api, &scope, CacheEffect::Denied).await;
                publish(
                    &feed,
                    &scope,
                    json!({"type":"error","code":"cloud_event_access_denied","status":403,"cacheRevoked":true}),
                );
                tokio::select! {_=cancel.cancelled()=>break,_=changes.changed()=>{},_=async{if let Some(f)=feed.upgrade(){f.retry.notified().await;}}=>{}};
                continue;
            }
            Err(Failure::Disabled) => {
                publish(&feed, &scope, json!({"type":"disabled"}));
                tokio::select! {_=cancel.cancelled()=>break,_=changes.changed()=>{},_=async{if let Some(f)=feed.upgrade(){f.retry.notified().await;}}=>{}};
                continue;
            }
            Err(Failure::Transient | Failure::Legacy) => {
                failures = failures.saturating_add(1);
                publish(&feed, &scope, json!({"type":"reconnecting"}));
            }
        }
        let wait = Duration::from_millis(
            (250u64 << failures.min(7)).min(30_000) + u64::from(uuid::Uuid::new_v4().as_bytes()[0]),
        );
        tokio::select! {_=cancel.cancelled()=>break,_=changes.changed()=>{},_=tokio::time::sleep(wait)=>{}};
    }
    cancel.cancel();
    publish(&feed, &scope, json!({"type":"closed","cacheRevoked":true}));
}
#[derive(Debug, PartialEq, Eq)]
enum Failure {
    /// The ticket request was malformed for this server (400/422).
    Legacy,
    Reset,
    Denied,
    Disabled,
    Transient,
}
// Only these service errors confirm denial of the requested account scope.
// An HTTP rejection can also come from an intermediary or the upgrade itself.
fn scoped_http_failure(status: u16, code: Option<&str>) -> Option<Failure> {
    if super::scope_refused(status, code) {
        return Some(Failure::Denied);
    }
    match (status, code) {
        (
            409,
            Some(
                "account_event_cursor_resync_required"
                | "account_event_cursor_ahead"
                | "account_event_scope_resync_required",
            ),
        ) => Some(Failure::Reset),
        _ => None,
    }
}

fn socket_failure(frame: &Value) -> Failure {
    match (frame["status"].as_u64(), frame["cacheRevoked"].as_bool()) {
        (Some(403), Some(true)) => Failure::Denied,
        (Some(409), _) => {
            scoped_http_failure(409, frame["code"].as_str()).unwrap_or(Failure::Transient)
        }
        _ => Failure::Transient,
    }
}

#[allow(clippy::too_many_arguments)]
async fn connect(
    api: &CloudApi,
    auth: &Auth,
    scope: &Scope,
    device: uuid::Uuid,
    cursor: &mut Option<String>,
    hints: bool,
    feed: &std::sync::Weak<Feed>,
    cancel: &CancellationToken,
) -> std::result::Result<(), Failure> {
    // Only a signed-out session is a denial. A refresh that could not reach
    // the network (offline, just woke from sleep) retries without touching
    // anything saved.
    let token = zeroize::Zeroizing::new(auth.access_token().await.map_err(|error| {
        let signed_out = matches!(
            error.downcast_ref::<crate::account::AccountError>(),
            Some(crate::account::AccountError::SignedOut | crate::account::AccountError::Changed)
        ) || matches!(
            error.downcast_ref::<zuse_rpc::TokenError>(),
            Some(zuse_rpc::TokenError::SignedOut)
        );
        if signed_out {
            Failure::Denied
        } else {
            Failure::Transient
        }
    })?);
    if !scope.matches(auth) {
        return Err(Failure::Denied);
    }
    let url = api
        .origin
        .join("/v1/cloud/events/ticket")
        .map_err(|_| Failure::Transient)?;
    let mut request = api
        .http
        .post(url)
        .bearer_auth(token.as_str())
        .json(&ticket_body(device, cursor.as_deref(), hints));
    request = request.header(
        "x-zuse-workspace",
        super::workspace_header(scope.organization.as_deref()),
    );
    let response = request.send().await.map_err(|_| Failure::Transient)?;
    let status = response.status().as_u16();
    // Checked before the body: framework rejections are not JSON.
    if matches!(status, 400 | 422) && hints {
        return Err(Failure::Legacy);
    }
    if response.content_length().is_some_and(|n| n > 8192) {
        return Err(Failure::Transient);
    }
    let mut body = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(|_| Failure::Transient)?;
        if body.len() + chunk.len() > 8192 {
            return Err(Failure::Transient);
        }
        body.extend_from_slice(&chunk);
    }
    let grant: Value = serde_json::from_slice(&body).map_err(|_| Failure::Transient)?;
    if let Some(failure) = scoped_http_failure(status, grant["error"].as_str()) {
        return Err(failure);
    }
    match status {
        404 => return Err(Failure::Disabled),
        503 if grant["error"] == "account_events_disabled" => return Err(Failure::Disabled),
        200 => {}
        _ => return Err(Failure::Transient),
    }
    let ticket = grant["ticket"]
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(Failure::Transient)?;
    if grant["protocol"] != PROTOCOL {
        return Err(Failure::Transient);
    }
    if !scope.matches(auth) {
        return Err(Failure::Denied);
    }
    let mut socket_url = api
        .origin
        .join("/v1/cloud/events")
        .map_err(|_| Failure::Transient)?;
    socket_url
        .set_scheme(if api.loopback { "ws" } else { "wss" })
        .map_err(|_| Failure::Transient)?;
    let mut request = socket_url
        .as_str()
        .into_client_request()
        .map_err(|_| Failure::Transient)?;
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        format!("{PROTOCOL}, auth.{ticket}")
            .parse()
            .map_err(|_| Failure::Transient)?,
    );
    let (mut socket, response) = tokio::time::timeout(
        Duration::from_secs(15),
        tokio_tungstenite::connect_async(request),
    )
    .await
    .map_err(|_| Failure::Transient)?
    .map_err(|error| match error {
        tokio_tungstenite::tungstenite::Error::Http(response) => {
            let body = response.body().as_deref().unwrap_or_default();
            let value: Value = serde_json::from_slice(body).unwrap_or_default();
            scoped_http_failure(response.status().as_u16(), value["error"].as_str())
                .unwrap_or(Failure::Transient)
        }
        _ => Failure::Transient,
    })?;
    if response
        .headers()
        .get("Sec-WebSocket-Protocol")
        .and_then(|v| v.to_str().ok())
        != Some(PROTOCOL)
    {
        return Err(Failure::Transient);
    }
    let mut token = token;
    let mut check = tokio::time::interval(RENEW_CHECK);
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let frame = tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            frame = socket.next() => match frame {
                Some(frame) => frame,
                None => break,
            },
            _ = check.tick() => {
                // The server ends a connection with the sign-in it was opened
                // with, and a new connection reads everything again.
                if let Some(next) = renewal(auth, scope, &token).await {
                    send(&mut socket, json!({"type":"renew","token":next.as_str()})).await?;
                    token = next;
                }
                continue;
            }
        };
        if !scope.matches(auth) {
            return Err(Failure::Denied);
        }
        match frame.map_err(|_| Failure::Transient)? {
            Message::Text(text) => {
                if text.len() > 1024 * 1024 {
                    return Err(Failure::Transient);
                }
                let mut value: Value =
                    serde_json::from_str(&text).map_err(|_| Failure::Transient)?;
                match value["type"].as_str() {
                    Some("events" | "reset" | "ready") => {
                        let next = value["cursor"]
                            .as_str()
                            .filter(|c| !c.is_empty() && c.len() <= 2048)
                            .ok_or(Failure::Transient)?
                            .to_owned();
                        validate(&mut value).map_err(|_| Failure::Transient)?;
                        // Cursor is host-internal. Only bounded invalidations cross
                        // the RPC boundary; late frames remain actor/scope tagged.
                        value
                            .as_object_mut()
                            .ok_or(Failure::Transient)?
                            .remove("cursor");
                        if value["type"] == "ready" {
                            value["type"] = json!("connected");
                        }
                        apply_cache_effect(api, scope, frame_cache_effect(&value)).await;
                        publish(feed, scope, value);
                        send(&mut socket, json!({"type":"ack","cursor":next})).await?;
                        *cursor = Some(next);
                    }
                    Some("error") => {
                        let failure = socket_failure(&value);
                        // The feed owner emits a confirmed denial or reset after
                        // invalidating the cache. Other server errors still reach
                        // consumers that reopen the feed. Expiry and unconfirmed
                        // 403s retry through the engine.
                        if failure == Failure::Transient
                            && !matches!(value["status"].as_u64(), Some(401 | 403))
                        {
                            publish(feed, scope, value);
                        }
                        return Err(failure);
                    }
                    // A frame type from a newer server: nothing this app
                    // can act on, and reconnecting over it would loop.
                    Some(_) => {}
                    None => return Err(Failure::Transient),
                }
            }
            Message::Ping(bytes) => {
                socket
                    .send(Message::Pong(bytes))
                    .await
                    .map_err(|_| Failure::Transient)?;
            }
            Message::Pong(_) => {}
            Message::Close(_) => return Err(Failure::Transient),
            _ => return Err(Failure::Transient),
        }
    }
    Err(Failure::Transient)
}
/// How often an open connection looks whether its sign-in was renewed.
/// [`Auth::access_token`] renews one that has less than 30 s left.
const RENEW_CHECK: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 10_000 });
/// The person's renewed sign-in, if `held` is an older one.
async fn renewal(
    auth: &Auth,
    scope: &Scope,
    held: &zeroize::Zeroizing<String>,
) -> Option<zeroize::Zeroizing<String>> {
    let current = zeroize::Zeroizing::new(auth.access_token().await.ok()?);
    (scope.matches(auth) && current != *held).then_some(current)
}
async fn send<S>(socket: &mut S, value: Value) -> std::result::Result<(), Failure>
where
    S: futures::Sink<Message> + Unpin,
{
    tokio::time::timeout(
        Duration::from_secs(10),
        socket.send(Message::Text(value.to_string().into())),
    )
    .await
    .map_err(|_| Failure::Transient)?
    .map_err(|_| Failure::Transient)
}
fn ticket_body(device: uuid::Uuid, cursor: Option<&str>, hints: bool) -> Value {
    let mut body = json!({"deviceId":device,"cursor":cursor});
    if hints {
        body["hintKinds"] = json!(HINT_KINDS);
    }
    body
}
/// Checks a frame's bounds and drops events of kinds this app doesn't know.
/// Events are invalidations only, so a dropped one never runs anything; it
/// only means this app doesn't refresh what a newer server's event is about.
fn validate(frame: &mut Value) -> Result<()> {
    if frame["type"] == "ready" {
        ensure!(frame["revalidate"] == true, "Invalid cloud checkpoint");
        return Ok(());
    }
    if frame["type"] == "reset" {
        ensure!(frame["cacheRevoked"] == true, "Invalid cloud reset");
        return Ok(());
    }
    let kinds: HashSet<_> = KINDS.into_iter().chain(HINT_KINDS).collect();
    let events = frame["events"]
        .as_array_mut()
        .ok_or_else(|| anyhow::anyhow!("Invalid cloud event batch"))?;
    ensure!(events.len() <= 128, "Cloud event batch too large");
    events.retain(|event| event["kind"].as_str().is_some_and(|s| kinds.contains(s)));
    let events = &frame["events"];
    let revoked = frame["revokedWorkspaceIds"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Invalid cloud revocation batch"))?;
    ensure!(revoked.len() <= 4096, "Cloud revocation batch too large");
    for event in events.as_array().into_iter().flatten() {
        ensure!(
            event["resourceId"].as_str().is_some_and(|s| !s.is_empty()
                && s.len() <= 512
                && !s.chars().any(char::is_control)),
            "Invalid cloud resource"
        );
    }
    for id in revoked {
        ensure!(
            id.as_str().is_some_and(|s| !s.is_empty()
                && s.len() <= 512
                && !s.chars().any(char::is_control)),
            "Invalid cloud revocation"
        );
    }
    Ok(())
}

/// What a feed frame or failure means for saved chat history on disk. Saved
/// history only ever paints provisionally: every open still makes a fresh,
/// authorized read, and that read forgets a workspace it is denied (403) or
/// finds deleted (404). A confirmed scope denial forgets that scope's history.
#[derive(Debug, PartialEq, Eq)]
enum CacheEffect {
    Keep,
    /// Missed invalidations (cursor expired, server reset): drop the saved
    /// sidebar catalog, which the next list read rebuilds; keep history.
    Catalog,
    /// These workspaces were withdrawn; keep every other chat.
    Forget(Vec<String>),
    /// Access to this feed's scope was denied.
    Denied,
}
fn frame_cache_effect(frame: &Value) -> CacheEffect {
    let revoked: Vec<String> = frame["revokedWorkspaceIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect();
    if !revoked.is_empty() {
        return CacheEffect::Forget(revoked);
    }
    if frame["cacheRevoked"] == true {
        return CacheEffect::Catalog;
    }
    CacheEffect::Keep
}
async fn apply_cache_effect(api: &CloudApi, scope: &Scope, effect: CacheEffect) {
    if effect == CacheEffect::Keep {
        return;
    }
    let cache_scope = api.cache_scope(&scope.actor, scope.organization.as_deref());
    #[cfg(not(target_arch = "wasm32"))]
    if !api.hosted {
        let origin = cache_scope.origin.to_owned();
        let scope = scope.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let cache_scope = super::CacheScope {
                origin: &origin,
                account: &scope.actor,
                organization: scope.organization.as_deref(),
                hosted: false,
            };
            super::invalidate_catalog(cache_scope, || match &effect {
                CacheEffect::Denied => super::invalidate_native_history(cache_scope, None),
                CacheEffect::Forget(ids) => {
                    let ids = ids.iter().map(String::as_str).collect::<Vec<_>>();
                    super::invalidate_native_history(cache_scope, Some(&ids));
                }
                _ => {}
            });
        })
        .await;
        return;
    }
    super::invalidate_catalog(cache_scope, || {});
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A personal profile and a team profile run in one process and share
    /// this manager. Opening one must not close the other's feed: a closed
    /// feed used to wipe every cloud chat from the sidebar each time the
    /// other profile reconnected.
    #[tokio::test]
    async fn personal_and_team_profiles_keep_separate_feeds() {
        let root = tempfile::tempdir().unwrap();
        let account = crate::account::Account::fixture_signed_in(
            root.path(),
            "http://127.0.0.1:1".into(),
            "alice",
        );
        let identity = |account| {
            Auth::new(crate::auth::AuthConfig::new(
                "http://127.0.0.1:1",
                root.path().to_path_buf(),
            ))
            .with_account(Some(account))
        };
        let personal = identity(account.clone());
        let team = identity(account.for_workspace("org-a".into(), "member-a".into()));
        let api = Arc::new(CloudApi::new("http://127.0.0.1:1").unwrap());
        let manager = Manager::default();
        let first = manager.get(api.clone(), personal.clone()).unwrap();
        let other = manager.get(api.clone(), team.clone()).unwrap();
        assert!(!Arc::ptr_eq(&first, &other));
        assert!(!first.cancel.is_cancelled());
        assert!(Arc::ptr_eq(
            &manager.get(api.clone(), personal).unwrap(),
            &first
        ));
        assert!(Arc::ptr_eq(&manager.get(api, team).unwrap(), &other));
        assert!(!other.cancel.is_cancelled());
    }
    /// Sign-ins last five minutes. Each renewal used to end the connection,
    /// and every view then read everything again.
    #[tokio::test]
    async fn a_renewed_sign_in_goes_on_on_the_open_connection() {
        use axum::{
            Router,
            extract::{
                State,
                ws::{Message as Frame, WebSocketUpgrade},
            },
            routing::{get, post},
        };
        #[derive(Default)]
        struct Seen {
            connections: usize,
            said: Vec<Value>,
        }
        type Shared = Arc<Mutex<Seen>>;
        let seen = Shared::default();
        let app = Router::new()
            .route(
                "/v1/cloud/events/ticket",
                post(|| async { axum::Json(json!({"protocol":PROTOCOL,"ticket":"a".repeat(64)})) }),
            )
            .route(
                "/v1/cloud/events",
                get(
                    |State(seen): State<Shared>, ws: WebSocketUpgrade| async move {
                        ws.protocols([PROTOCOL])
                            .on_upgrade(|mut socket| async move {
                                seen.lock().unwrap().connections += 1;
                                let ready =
                                    json!({"type":"ready","cursor":"first","revalidate":true});
                                let _ = socket.send(Frame::Text(ready.to_string().into())).await;
                                while let Some(Ok(frame)) = socket.recv().await {
                                    if let Frame::Text(text) = frame {
                                        let said = serde_json::from_str(&text).unwrap();
                                        seen.lock().unwrap().said.push(said);
                                    }
                                }
                            })
                    },
                ),
            )
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let directory = tempfile::tempdir().unwrap();
        let account = crate::account::Account::fixture_signed_in(
            directory.path(),
            crate::account::API_URL.into(),
            "owner",
        );
        let auth = Auth::new(crate::auth::AuthConfig::new(&origin, directory.path()))
            .with_account(Some(account.clone()));
        let api = Arc::new(CloudApi::hosted(&origin).unwrap());
        let manager = Manager::default();
        let _feed = manager.get(api, auth.clone()).unwrap();
        let said = |count: usize| {
            let seen = seen.clone();
            async move {
                tokio::time::timeout(Duration::from_secs(20), async {
                    while seen.lock().unwrap().said.len() < count {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .expect("the app says it");
            }
        };
        said(1).await;
        assert_eq!(
            seen.lock().unwrap().said[0],
            json!({"type":"ack","cursor":"first"})
        );
        // The fixture's tokens differ by the second they were made in.
        let old = auth.access_token().await.unwrap();
        while auth.access_token().await.unwrap() == old {
            tokio::time::sleep(Duration::from_millis(200)).await;
            account.fixture_install("owner");
        }
        said(2).await;
        let seen = seen.lock().unwrap();
        assert_eq!(seen.said[1]["type"], "renew");
        assert_ne!(seen.said[1]["token"], json!(old));
        assert_eq!(seen.connections, 1, "the renewal ended the connection");
        server.abort();
    }
    #[tokio::test]
    async fn ticket_reports_confirmed_enrollment_refusals() {
        use axum::{
            Router, extract::State, http::StatusCode, response::IntoResponse, routing::post,
        };

        async fn ticket(
            State(code): State<Arc<Mutex<Option<&'static str>>>>,
            headers: axum::http::HeaderMap,
        ) -> axum::response::Response {
            assert_eq!(headers["x-zuse-workspace"], "organization:team");
            match *code.lock().unwrap() {
                Some(code) => {
                    (StatusCode::FORBIDDEN, axum::Json(json!({"error":code}))).into_response()
                }
                None => (
                    StatusCode::FORBIDDEN,
                    axum::response::Html("<h1>Forbidden</h1>"),
                )
                    .into_response(),
            }
        }

        let response = Arc::new(Mutex::new(None));
        let app = Router::new()
            .route("/v1/cloud/events/ticket", post(ticket))
            .with_state(response.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let directory = tempfile::tempdir().unwrap();
        let account = crate::account::Account::fixture_signed_in(
            directory.path(),
            crate::account::API_URL.into(),
            "owner",
        )
        .for_workspace("team".into(), "member".into());
        let auth = Auth::new(crate::auth::AuthConfig::new(&origin, directory.path()))
            .with_account(Some(account));
        let api = CloudApi::hosted(&origin).unwrap();
        let scope = Scope::current(&auth).unwrap();
        for (code, expected) in [
            (Some("organization_access_denied"), Failure::Denied),
            (Some("github_installation_unavailable"), Failure::Denied),
            (Some("github_enrollment_identity_mismatch"), Failure::Denied),
            (
                Some("github_organization_membership_required"),
                Failure::Denied,
            ),
            (Some("github_repository_access_denied"), Failure::Transient),
            (None, Failure::Transient),
        ] {
            *response.lock().unwrap() = code;
            assert_eq!(
                connect(
                    &api,
                    &auth,
                    &scope,
                    uuid::Uuid::nil(),
                    &mut None,
                    false,
                    &std::sync::Weak::new(),
                    &CancellationToken::new(),
                )
                .await,
                Err(expected),
                "{code:?}"
            );
        }
        server.abort();
    }

    #[test]
    fn only_confirmed_account_refusals_are_denials() {
        for code in [
            "workspace_access_denied",
            "organization_access_denied",
            "account_event_scope_changed",
        ] {
            assert_eq!(scoped_http_failure(403, Some(code)), Some(Failure::Denied));
        }
        assert_eq!(scoped_http_failure(403, None), None);
        assert_eq!(
            scoped_http_failure(403, Some("account_event_origin_rejected")),
            None
        );
        assert_eq!(
            scoped_http_failure(409, Some("workspace_seat_payment_pending")),
            None
        );
        assert_eq!(
            scoped_http_failure(409, Some("account_event_cursor_resync_required")),
            Some(Failure::Reset)
        );
        let expired =
            json!({"type":"error","code":"invalid_workos_token","status":401,"cacheRevoked":true});
        assert_eq!(socket_failure(&expired), Failure::Transient);
        let denied = json!({"type":"error","code":"workspace_access_denied","status":403,"cacheRevoked":true});
        assert_eq!(socket_failure(&denied), Failure::Denied);
        let resync = json!({"type":"error","code":"account_event_scope_resync_required","status":409,"cacheRevoked":true});
        assert_eq!(socket_failure(&resync), Failure::Reset);
        let unavailable = json!({"type":"error","code":"x","status":503,"cacheRevoked":true});
        assert_eq!(socket_failure(&unavailable), Failure::Transient);
    }

    #[test]
    fn reset_only_invalidates_the_catalog_and_workspace_revocation_is_specific() {
        let revoked = json!({"type":"events","events":[],"revokedWorkspaceIds":["gone"]});
        assert_eq!(
            frame_cache_effect(&revoked),
            CacheEffect::Forget(vec!["gone".into()])
        );
        let reset = json!({"type":"reset","cacheRevoked":true});
        assert_eq!(frame_cache_effect(&reset), CacheEffect::Catalog);
        let events = json!({"type":"events","events":[{"kind":"workspace","resourceId":"w"}],"revokedWorkspaceIds":[]});
        assert_eq!(frame_cache_effect(&events), CacheEffect::Keep);
        assert_eq!(
            frame_cache_effect(&json!({"type":"connected","revalidate":true})),
            CacheEffect::Keep
        );
    }
    #[test]
    fn account_invalidations_are_bounded_and_never_accept_command_frames() {
        let frame = json!({"type":"events","events":[{"kind":"workspace","resourceId":"w"}],"revokedWorkspaceIds":[]});
        assert!(validate(&mut frame.clone()).is_ok());
        // A command (or any kind a newer server added) is dropped from the
        // batch, never run, and never fails the rest of it.
        let mut command = frame.clone();
        command["events"] =
            json!([{"kind":"executeTool","resourceId":"x"},{"kind":"workspace","resourceId":"w"}]);
        assert!(validate(&mut command).is_ok());
        assert_eq!(command, frame);
        let mut huge = frame.clone();
        huge["events"] = json!(vec![frame["events"][0].clone(); 129]);
        assert!(validate(&mut huge).is_err());
        let mut malformed = frame;
        malformed["revokedWorkspaceIds"] = json!(["w\nother"]);
        assert!(validate(&mut malformed).is_err());
        assert!(validate(&mut json!({"type":"reset","cacheRevoked":true})).is_ok());
        assert!(validate(&mut json!({"type":"reset","cacheRevoked":false})).is_err());
    }
    #[test]
    fn hint_kinds_are_requested_accepted_and_dropped_for_older_servers() {
        for kind in HINT_KINDS {
            let frame = json!({"type":"events","events":[{"kind":kind,"resourceId":"r"}],"revokedWorkspaceIds":[]});
            assert!(validate(&mut frame.clone()).is_ok(), "{kind}");
        }
        let device = uuid::Uuid::nil();
        assert_eq!(
            ticket_body(device, Some("c"), true),
            json!({"deviceId":device,"cursor":"c","hintKinds":["machine-image","billing","computer-request","pull-request"]})
        );
        assert_eq!(
            ticket_body(device, None, false),
            json!({"deviceId":device,"cursor":null})
        );
    }
}
