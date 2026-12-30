//! External connections: persisted grants and the engine checks shared by MCP transports.
use super::*;
mod asking;
mod delegated;
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    sync::{Arc, Mutex},
};
use zuse_protocol::{Chat, SandboxLevel};

pub(crate) const MANAGE: &str = "ManageMcpConnections";
pub(crate) const REQUEST: &str = "ExternalMcpRequest";
const MAX_AGE: i64 = 30 * 24 * 60 * 60;
use zuse_mcp::{EXTERNAL_READ_TOOLS as READ_TOOLS, EXTERNAL_WRITE_TOOLS as WRITE_TOOLS};

/// Tool dispatchers per grant, with the grant's expiry.
type ToolCache = HashMap<String, (i64, Arc<zuse_mcp::Tools>)>;
#[derive(Clone)]
pub(crate) struct Access {
    db: Arc<Mutex<Connection>>,
    changed: watch::Sender<u64>,
    pub(crate) asked: Arc<asking::Asked>,
    agents: Arc<Mutex<HashMap<String, (String, String)>>>,
    tools: Option<Arc<Mutex<ToolCache>>>,
    /// Chats this connection created on another computer, until the row syncs here.
    remote_chats: Arc<Mutex<HashMap<String, String>>>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Grant {
    pub id: String,
    pub name: String,
    pub projects: BTreeSet<String>,
    pub execute: bool,
    pub expires_at: i64,
    pub resource: Option<String>,
}
impl Access {
    pub(crate) fn open(root: &Path) -> Result<Self> {
        let path = root.join("mcp-connections.sqlite");
        let db = Connection::open(&path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS grants (id TEXT PRIMARY KEY, token_hash TEXT UNIQUE NOT NULL, value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS oauth_clients (id TEXT PRIMARY KEY, value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS oauth_codes (hash TEXT PRIMARY KEY, value TEXT NOT NULL, expires_at INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS external_chats (chat TEXT PRIMARY KEY, grant_id TEXT NOT NULL); CREATE TABLE IF NOT EXISTS pending_revocations (computer TEXT NOT NULL, grant_id TEXT NOT NULL, PRIMARY KEY(computer,grant_id)); CREATE TABLE IF NOT EXISTS revoked_delegations (grant_id TEXT PRIMARY KEY)")?;
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            changed: watch::channel(0).0,
            asked: Arc::default(),
            agents: Arc::default(),
            tools: Some(Arc::default()),
            remote_chats: Arc::default(),
        })
    }
    fn get(&self, token: &str) -> Result<Grant> {
        ensure!(token.len() == 64, "Invalid external connection");
        let value: Option<String> = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Connection storage unavailable"))?
            .query_row(
                "SELECT value FROM grants WHERE token_hash=?1",
                [hash(token)],
                |r| r.get(0),
            )
            .optional()?;
        let grant: Grant = serde_json::from_str(
            &value.ok_or_else(|| anyhow::anyhow!("Invalid external connection"))?,
        )?;
        ensure!(grant.expires_at > now(), "External connection expired");
        Ok(grant)
    }
    fn list(&self) -> Result<Vec<Grant>> {
        let db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Connection storage unavailable"))?;
        let mut stmt = db.prepare(
            "SELECT value FROM grants WHERE token_hash NOT LIKE 'delegated:%' ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }
    /// Other computers that hold a delegated copy are told before the grant goes.
    fn revoke(&self, id: &str, computers: &BTreeSet<String>) -> Result<()> {
        {
            let mut db = self
                .db
                .lock()
                .map_err(|_| anyhow::anyhow!("Connection storage unavailable"))?;
            let tx = db.transaction()?;
            for computer in computers {
                tx.execute(
                    "INSERT OR IGNORE INTO pending_revocations VALUES (?1,?2)",
                    params![computer, id],
                )?;
            }
            tx.execute("DELETE FROM grants WHERE id=?1", [id])?;
            tx.commit()?;
        }
        if let Some(tools) = &self.tools {
            tools
                .lock()
                .map_err(|_| anyhow::anyhow!("Connection storage unavailable"))?
                .remove(id);
        }
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
        Ok(())
    }
}
/// Stores a new connection inside the caller's transaction or connection.
fn issue_in(
    db: &Connection,
    name: String,
    projects: BTreeSet<String>,
    execute: bool,
    resource: Option<String>,
) -> Result<Value> {
    ensure!(
        !name.trim().is_empty() && name.len() <= 100,
        "Connection name must contain 1 to 100 bytes"
    );
    ensure!(
        !projects.is_empty() && projects.len() <= 200,
        "Select at least one project, up to 200"
    );
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let grant = Grant {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        projects,
        execute,
        expires_at: now() + MAX_AGE,
        resource,
    };
    db.execute(
        "INSERT INTO grants VALUES (?1, ?2, ?3)",
        params![grant.id, hash(&token), serde_json::to_string(&grant)?],
    )?;
    Ok(json!({"connection":grant,"token":token,"expiresIn":MAX_AGE}))
}
fn hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
fn denied() -> RpcError {
    RpcError::Capability("mcp.access_denied".into())
}
fn invalid_token() -> RpcError {
    RpcError::Capability("mcp.invalid_token".into())
}
fn failure(e: impl std::fmt::Display) -> RpcError {
    RpcError::Failed(e.to_string())
}

impl EngineRpc {
    pub(crate) async fn mcp_manage(&self, params: Value) -> Result<RpcReply, RpcError> {
        let access = self.mcp_access.as_ref().ok_or_else(denied)?;
        match params["action"].as_str() {
            Some("answer") => {
                let id = params["id"].as_str().ok_or_else(denied)?;
                if params["allow"] != true {
                    access.deny(id);
                    return RpcReply::value(&json!({"allowed":false}));
                }
                let request = access.request_of(id).ok_or_else(|| {
                    RpcError::BadParams(
                        "This request is no longer waiting. Start again from the app.".into(),
                    )
                })?;
                let may_run = request["scope"]
                    .as_str()
                    .is_some_and(|scope| scope.split_whitespace().any(|s| s == "execute"));
                let granted = json!({"action":"authorize","request":request,"projects":params["projects"],"execute":may_run && params["execute"] == true});
                let RpcReply::Value(code) = Box::pin(self.mcp_manage(granted)).await? else {
                    return Err(denied());
                };
                access.allow(id, &code).map_err(failure)?;
                RpcReply::value(&json!({"allowed":true}))
            }
            Some("authorize") => {
                let projects: BTreeSet<String> =
                    serde_json::from_value(params["projects"].clone()).map_err(|_| denied())?;
                for id in projects {
                    let space = self
                        .workspace
                        .space(&id)
                        .map_err(failure)?
                        .ok_or_else(denied)?;
                    if !self.reaches(&space.device_id) {
                        return Err(denied());
                    }
                }
                RpcReply::value(&access.authorize(&params).map_err(failure)?)
            }
            Some("revoke") => {
                let id = params["id"].as_str().ok_or_else(denied)?;
                let computers = match access.by_id(id) {
                    Ok(grant) => self.remote_computers(&grant),
                    Err(_) => BTreeSet::new(),
                };
                access.revoke(id, &computers).map_err(failure)?;
                self.deliver_revocations(&computers).await;
                RpcReply::value(&json!({"revoked":true}))
            }
            Some("release") => {
                let chat = params["chatId"].as_str().ok_or_else(denied)?;
                if self.sessions.turn_in_flight(chat) {
                    return Err(RpcError::BadParams(
                        "Stop this conversation before releasing it".into(),
                    ));
                }
                let handle = self.doc_host.open(chat).map_err(failure)?;
                if !handle.watch_queue().borrow().is_empty()
                    || handle
                        .doc_arc()
                        .read_commands()
                        .map_err(failure)?
                        .iter()
                        .any(|command| command.status == zuse_doc::SessionCommandStatus::Pending)
                {
                    return Err(RpcError::BadParams(
                        "Clear pending work before releasing this conversation".into(),
                    ));
                }
                access
                    .db
                    .lock()
                    .map_err(|_| denied())?
                    .execute("DELETE FROM external_chats WHERE chat=?1", [chat])
                    .map_err(failure)?;
                access.retire_session(chat);
                RpcReply::value(&json!({"released":true}))
            }
            Some("list") => RpcReply::value(&access.list().map_err(failure)?),
            // Projects an app may be granted, grouped by computer, this one first.
            Some("choices") => {
                let here = self.doc_host.device_id();
                let names: HashMap<String, String> = self
                    .workspace
                    .read_devices()
                    .map_err(failure)?
                    .into_iter()
                    .map(|device| (device.id, device.name))
                    .collect();
                let mut computers: BTreeMap<(bool, String), Vec<Value>> = BTreeMap::new();
                for space in self.workspace.read_spaces().map_err(failure)? {
                    if self.reaches(&space.device_id) {
                        computers
                            .entry((space.device_id != here, space.device_id.clone()))
                            .or_default()
                            .push(json!({"id":space.id,"name":space.name,"path":space.path}));
                    }
                }
                let computers = computers
                    .into_iter()
                    .map(|((remote, id), projects)| {
                        json!({"id":id,"name":names.get(&id),"local":!remote,"projects":projects})
                    })
                    .collect::<Vec<_>>();
                RpcReply::value(&computers)
            }
            _ => Err(RpcError::BadParams("Unknown connection action".into())),
        }
    }

    pub(crate) async fn external_mcp(&self, params: Value) -> Result<RpcReply, RpcError> {
        let access = self.mcp_access.as_ref().ok_or_else(denied)?.clone();
        let token = params["token"]
            .as_str()
            .ok_or_else(invalid_token)?
            .to_owned();
        let grant = access.get(&token).map_err(|_| invalid_token())?;
        if grant
            .resource
            .as_deref()
            .is_some_and(|resource| params["resource"].as_str() != Some(resource))
        {
            return Err(invalid_token());
        }
        let reply = self
            .mcp_with_grant(params, grant, Some(token.clone()))
            .await;
        if reply.is_err() && access.get(&token).is_err() {
            return Err(invalid_token());
        }
        reply
    }

    async fn mcp_with_grant(
        &self,
        params: Value,
        grant: Grant,
        token: Option<String>,
    ) -> Result<RpcReply, RpcError> {
        let access = self.mcp_access.as_ref().ok_or_else(denied)?.clone();
        let request = &params["request"];
        if request["jsonrpc"] != "2.0" || !request.is_object() {
            return Err(RpcError::BadParams("Invalid MCP request".into()));
        }
        let method = request["method"]
            .as_str()
            .ok_or_else(|| RpcError::BadParams("Missing MCP method".into()))?;
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let args = request.get("params").cloned().unwrap_or(json!({}));
        let tools = {
            let mut cache = access
                .tools
                .as_ref()
                .ok_or_else(denied)?
                .lock()
                .map_err(|_| denied())?;
            cache.retain(|_, (expires, _)| *expires > now());
            if let Some((_, tools)) = cache.get(&grant.id) {
                tools.clone()
            } else {
                if cache.len() >= 64 {
                    return Err(RpcError::Failed(
                        "Too many active external connections".into(),
                    ));
                }
                let mut engine = self.clone();
                engine.mcp_access = None;
                let scoped = Scoped {
                    engine,
                    access: access.without_tools(),
                    token: token.unwrap_or_default(),
                    grant: grant.clone(),
                };
                let tools = Arc::new(zuse_mcp::Tools::new(Arc::new(zuse_mcp::Zuse::with_client(
                    zuse_rpc::memory_client(Arc::new(scoped)),
                    zuse_mcp::Origin::default(),
                ))));
                cache.insert(grant.id.clone(), (grant.expires_at, tools.clone()));
                tools
            }
        };
        let allowed = |name: &str| {
            READ_TOOLS.contains(&name) || (grant.execute && WRITE_TOOLS.contains(&name))
        };
        if method == "tools/call" && !args["name"].as_str().is_some_and(allowed) {
            return Err(denied());
        }
        let mut result = zuse_mcp::handle_request(&tools, id, method, args).await;
        if method == "tools/list"
            && let Some(entries) = result
                .pointer_mut("/result/tools")
                .and_then(Value::as_array_mut)
        {
            entries.retain(|tool| tool["name"].as_str().is_some_and(allowed));
        }
        // Revocation also fences replies from reads that were already running.
        access.by_id(&grant.id).map_err(|_| denied())?;
        RpcReply::value(&result)
    }
}

#[derive(Clone)]
struct Scoped {
    engine: EngineRpc,
    access: Access,
    token: String,
    grant: Grant,
}
impl Scoped {
    fn authorized(&self) -> Result<Grant> {
        if self.token.is_empty() {
            self.access.by_id(&self.grant.id)
        } else {
            self.access.get(&self.token)
        }
    }
    fn project(&self, id: &str) -> Result<Space, RpcError> {
        if !self.grant.projects.contains(id) {
            return Err(denied());
        }
        let space = self
            .engine
            .workspace
            .space(id)
            .map_err(failure)?
            .ok_or_else(denied)?;
        if space.device_id != self.engine.doc_host.device_id() {
            return Err(denied());
        }
        Ok(space)
    }
    fn chat(&self, id: &str) -> Result<Chat, RpcError> {
        let chat = self
            .engine
            .workspace
            .chat(id)
            .map_err(failure)?
            .ok_or_else(denied)?;
        if chat.device_id != self.engine.doc_host.device_id() {
            return Err(denied());
        }
        self.project(chat.space_id.as_deref().ok_or_else(denied)?)?;
        Ok(chat)
    }
    fn execution(&self, chat: &Chat) -> Result<(), RpcError> {
        if !self.grant.execute || chat.archived {
            return Err(denied());
        }
        let config = chat.config.as_ref().ok_or_else(denied)?;
        if config.sandbox != SandboxLevel::WorkspaceWrite {
            return Err(denied());
        }
        let project = self.project(chat.space_id.as_deref().ok_or_else(denied)?)?;
        let root = std::fs::canonicalize(&project.path).map_err(|_| denied())?;
        let cwd = std::fs::canonicalize(chat.cwd.as_deref().unwrap_or(&project.path))
            .map_err(|_| denied())?;
        if !cwd.starts_with(root) {
            return Err(denied());
        }
        if self.engine.sessions.has_run(&chat.id) {
            let (grant, sandbox, automatic) = self
                .engine
                .sessions
                .external_run_posture(&chat.id)
                .ok_or_else(denied)?;
            if grant != self.grant.id || sandbox != SandboxLevel::WorkspaceWrite || automatic {
                return Err(denied());
            }
        }
        Ok(())
    }
    /// Only this narrow operation set is available. Raw control, files, terminals,
    /// settings, credentials and arbitrary mutations remain inaccessible.
    fn admit(&self, method: &str, params: &mut Value) -> Result<(), RpcError> {
        if params["targetDeviceId"]
            .as_str()
            .is_some_and(|id| id != self.engine.doc_host.device_id())
        {
            return Err(denied());
        }
        match method {
            methods::LOCAL_DEVICE
            | methods::ENGINE_INFO
            | methods::LIST_HARNESSES
            | methods::LIST_MODELS
            | methods::WATCH_DEVICES
            | methods::WATCH_SPACES
            | methods::WATCH_CHATS
            | methods::WATCH_SESSIONS => {
                params["delta"] = json!(false);
            }
            methods::WATCH_DOC_MESSAGES => {
                self.chat(params["chatId"].as_str().ok_or_else(denied)?)?;
            }
            // A saved tool output is named `<chat>/<part>`; only granted chats' outputs.
            methods::FETCH_TOOL_BLOB => {
                let (chat, _) = params["blobRef"]
                    .as_str()
                    .and_then(|reference| reference.split_once('/'))
                    .ok_or_else(denied)?;
                self.chat(chat)?;
            }
            methods::MUTATE => {
                if !self.grant.execute {
                    return Err(denied());
                }
                match params["op"].as_str() {
                    Some("createChat") => {
                        let project =
                            self.project(params["spaceId"].as_str().ok_or_else(denied)?)?;
                        if params["deviceId"].as_str() != Some(self.engine.doc_host.device_id()) {
                            return Err(denied());
                        }
                        if !params["cwd"].is_null() && params["cwd"] != project.path {
                            return Err(denied());
                        }
                        params["cwd"] = json!(project.path);
                        self.access
                            .bind(
                                params["chatId"].as_str().ok_or_else(denied)?,
                                &self.grant.id,
                            )
                            .map_err(failure)?;
                        let config: ChatConfig = serde_json::from_value(params["config"].clone())
                            .map_err(|_| denied())?;
                        if config.sandbox != SandboxLevel::WorkspaceWrite
                            || !config.model_options.is_empty()
                        {
                            return Err(denied());
                        }
                        if let Some(parent) = params["parentChatId"].as_str() {
                            let parent = self.chat(parent)?;
                            if parent.space_id.as_deref() != Some(&project.id) {
                                return Err(denied());
                            }
                        }
                    }
                    Some("renameChat") => {
                        self.chat(params["chatId"].as_str().ok_or_else(denied)?)?;
                    }
                    _ => return Err(denied()),
                }
            }
            methods::QUEUE_MESSAGE | methods::QUEUE_COMMAND => {
                let chat = self.chat(params["chatId"].as_str().ok_or_else(denied)?)?;
                if !self.grant.execute {
                    return Err(denied());
                }
                let interrupt =
                    method == methods::QUEUE_COMMAND && params["command"]["kind"] == "interrupt";
                if !interrupt {
                    self.execution(&chat)?;
                }
                if method == methods::QUEUE_COMMAND {
                    let command: zuse_protocol::session_commands::QueueCommandParams =
                        serde_json::from_value(params.clone()).map_err(|_| denied())?;
                    if !command.transfers.is_empty() {
                        return Err(denied());
                    }
                    match command.command {
                        SessionCommandPayload::Run { request, .. } => {
                            if request.sandbox != SandboxLevel::WorkspaceWrite
                                || request.auto_approve
                                || request.mcp.is_some()
                                || request.resume.is_some()
                                || !request.attachments.is_empty()
                                || request.worktree.is_some()
                                || !request.model_options.is_empty()
                            {
                                return Err(denied());
                            }
                            let project =
                                self.project(chat.space_id.as_deref().ok_or_else(denied)?)?;
                            let root = std::fs::canonicalize(project.path).map_err(|_| denied())?;
                            if !std::fs::canonicalize(request.cwd)
                                .map_err(|_| denied())?
                                .starts_with(root)
                            {
                                return Err(denied());
                            }
                        }
                        SessionCommandPayload::Steer { .. }
                        | SessionCommandPayload::Interrupt {} => (),
                        _ => return Err(denied()),
                    }
                } else if params["attachments"]
                    .as_array()
                    .is_some_and(|v| !v.is_empty())
                {
                    return Err(denied());
                }
                // A stop starts no work, so it never claims the conversation.
                if !interrupt {
                    self.access
                        .bind(&chat.id, &self.grant.id)
                        .map_err(failure)?;
                }
                params["automated"] = json!(true);
            }
            _ => return Err(denied()),
        }
        Ok(())
    }
    fn filter(&self, method: &str, value: &mut Value, params: &Value) -> Result<(), RpcError> {
        if method == methods::WATCH_DOC_MESSAGES {
            self.chat(params["chatId"].as_str().ok_or_else(denied)?)?;
        }
        if let Some(rows) = value.as_array_mut() {
            match method {
                methods::WATCH_DEVICES => rows.retain(|r| {
                    r["id"].as_str().is_some_and(|id| {
                        id == self.engine.doc_host.device_id()
                            || !self.engine.granted_on(&self.grant, id).is_empty()
                    })
                }),
                methods::WATCH_SPACES => {
                    rows.retain(|r| r["id"].as_str().is_some_and(|id| self.visible_space(id)))
                }
                methods::WATCH_CHATS => {
                    rows.retain(|r| r["id"].as_str().is_some_and(|id| self.visible_chat(id)))
                }
                methods::WATCH_SESSIONS => {
                    rows.retain(|r| r["chatId"].as_str().is_some_and(|id| self.visible_chat(id)))
                }
                _ => (),
            }
        }
        Ok(())
    }
    /// Listed when granted and on this computer or one the grant can reach.
    fn visible_space(&self, id: &str) -> bool {
        self.grant.projects.contains(id)
            && self
                .engine
                .workspace
                .space(id)
                .ok()
                .flatten()
                .is_some_and(|space| self.engine.reaches(&space.device_id))
    }
    fn visible_chat(&self, id: &str) -> bool {
        self.engine
            .workspace
            .chat(id)
            .ok()
            .flatten()
            .is_some_and(|chat| {
                chat.space_id.as_deref().is_some_and(|space| {
                    self.visible_space(space)
                        && self
                            .engine
                            .workspace
                            .space(space)
                            .ok()
                            .flatten()
                            .is_some_and(|space| space.device_id == chat.device_id)
                })
            })
    }
}
#[async_trait]
impl RpcService for Scoped {
    async fn handle(&self, method: &str, mut params: Value) -> Result<RpcReply, RpcError> {
        self.authorized().map_err(|_| denied())?;
        if !params.is_object() {
            return Err(denied());
        }
        let target = self.target(method, &params)?;
        let local = target == self.engine.doc_host.device_id();
        let reply = if local {
            self.admit(method, &mut params)?;
            self.engine.handle(method, params.clone()).await?
        } else {
            // The computer that runs the work checks its own projects, paths and runs.
            self.delegate(&target, method, params.clone()).await?
        };
        let reply = match reply {
            RpcReply::TypedStream(stream) => RpcReply::Stream(
                stream
                    .filter_map(|item| async move {
                        let encoded = item.encode(0).ok()?;
                        serde_json::from_str::<Value>(&encoded)
                            .ok()?
                            .get("item")
                            .cloned()
                    })
                    .boxed(),
            ),
            reply => reply,
        };
        match reply {
            RpcReply::Value(mut value) => {
                if local {
                    self.filter(method, &mut value, &params)?;
                }
                Ok(RpcReply::Value(value))
            }
            RpcReply::Stream(stream) => {
                let context = self.clone();
                let method = method.to_owned();
                let changed = self.access.changed.subscribe();
                Ok(RpcReply::Stream(futures::stream::unfold((stream, context, method, params, changed), move |(mut stream, context, method, params, mut changed)| async move {
                    loop {
                        if context.authorized().is_err() { return None; }
                        let remaining = (context.grant.expires_at - now()).max(0) as u64;
                        tokio::select! {
                            item = stream.next() => {
                                let mut value = item?;
                                if context.authorized().is_err() || (local && context.filter(&method, &mut value, &params).is_err()) { return None; }
                                return Some((value, (stream, context, method, params, changed)));
                            }
                            _ = changed.changed() => continue,
                            _ = tokio::time::sleep(Duration::from_secs(remaining)) => return None,
                        }
                    }
                }).boxed()))
            }
            RpcReply::TypedStream(_) => unreachable!("typed streams converted above"),
        }
    }
}

/// Registered clients and single-use codes belong to this computer, alongside grants.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Client {
    client_id: String,
    client_name: String,
    redirect_uris: Vec<String>,
    registered_at: i64,
    approved_at: Option<i64>,
}
#[derive(Serialize, Deserialize)]
struct Code {
    client_id: String,
    redirect_uri: String,
    challenge: String,
    resource: String,
    name: String,
    projects: BTreeSet<String>,
    execute: bool,
    expires_at: i64,
}
impl Access {
    fn register(&self, input: &Value) -> Result<Value> {
        let redirects: Vec<String> = serde_json::from_value(input["redirect_uris"].clone())?;
        ensure!(
            !redirects.is_empty() && redirects.len() <= 10,
            "Invalid redirect URIs"
        );
        for redirect in &redirects {
            let uri = url::Url::parse(redirect)?;
            ensure!(
                redirect.len() <= 2048
                    && uri.fragment().is_none()
                    && uri.username().is_empty()
                    && uri.password().is_none()
                    && (uri.scheme() == "https"
                        || (uri.scheme() == "http"
                            && matches!(
                                uri.host_str(),
                                Some("localhost" | "127.0.0.1" | "[::1]")
                            ))),
                "Redirect requires HTTPS or localhost"
            );
        }
        let name = input["client_name"].as_str().unwrap_or("External app");
        ensure!(!name.is_empty() && name.len() <= 100, "Invalid client name");
        ensure!(
            input["token_endpoint_auth_method"]
                .as_str()
                .unwrap_or("none")
                == "none",
            "Only public clients are supported"
        );
        let client = Client {
            client_id: uuid::Uuid::new_v4().to_string(),
            client_name: name.into(),
            redirect_uris: redirects,
            registered_at: now(),
            approved_at: None,
        };
        let db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Connection storage unavailable"))?;
        db.execute("DELETE FROM oauth_clients WHERE (json_extract(value,'$.approvedAt') IS NULL AND json_extract(value,'$.registeredAt') < ?1) OR json_extract(value,'$.approvedAt') < ?2", params![now()-600, now()-MAX_AGE-600])?;
        let count: i64 = db.query_row("SELECT COUNT(*) FROM oauth_clients", [], |r| r.get(0))?;
        ensure!(count < 512, "Client registration limit reached");
        db.execute(
            "INSERT INTO oauth_clients VALUES (?1,?2)",
            params![client.client_id, serde_json::to_string(&client)?],
        )?;
        Ok(
            json!({"client_id":client.client_id,"client_name":client.client_name,"redirect_uris":client.redirect_uris,
            "token_endpoint_auth_method":"none","grant_types":["authorization_code"],"response_types":["code"]}),
        )
    }
    fn client(&self, id: &str, redirect: &str) -> Result<Client> {
        let db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Connection storage unavailable"))?;
        let value: String =
            db.query_row("SELECT value FROM oauth_clients WHERE id=?1", [id], |r| {
                r.get(0)
            })?;
        let client: Client = serde_json::from_str(&value)?;
        ensure!(
            client.redirect_uris.iter().any(|r| r == redirect),
            "Unregistered redirect URI"
        );
        Ok(client)
    }
    fn authorize(&self, params: &Value) -> Result<Value> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let request = &params["request"];
        let field = |name: &str| {
            request[name]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("Missing authorization field"))
        };
        let mut client = self.client(field("client_id")?, field("redirect_uri")?)?;
        let challenge = field("code_challenge")?;
        ensure!(
            challenge.len() == 43 && URL_SAFE_NO_PAD.decode(challenge)?.len() == 32,
            "PKCE S256 is required"
        );
        ensure!(
            field("code_challenge_method")? == "S256" && field("response_type")? == "code",
            "Unsupported authorization flow"
        );
        let projects: BTreeSet<String> = serde_json::from_value(params["projects"].clone())?;
        ensure!(
            !projects.is_empty() && projects.len() <= 200,
            "Select projects, up to 200"
        );
        let code = Code {
            client_id: client.client_id.clone(),
            redirect_uri: field("redirect_uri")?.into(),
            challenge: challenge.into(),
            resource: field("resource")?.into(),
            name: client.client_name.clone(),
            projects,
            execute: params["execute"] == true,
            expires_at: now() + 600,
        };
        let secret = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Connection storage unavailable"))?;
        db.execute("DELETE FROM oauth_codes WHERE expires_at<=?1", [now()])?;
        let count: i64 = db.query_row("SELECT COUNT(*) FROM oauth_codes", [], |r| r.get(0))?;
        ensure!(count < 512, "Authorization limit reached");
        client.approved_at = Some(now());
        db.execute(
            "UPDATE oauth_clients SET value=?2 WHERE id=?1",
            params![client.client_id, serde_json::to_string(&client)?],
        )?;
        db.execute(
            "INSERT INTO oauth_codes VALUES (?1,?2,?3)",
            params![
                hash(&secret),
                serde_json::to_string(&code)?,
                code.expires_at
            ],
        )?;
        Ok(json!({"code":secret,"redirectUri":code.redirect_uri}))
    }
    fn exchange(&self, input: &Value) -> Result<Value> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let field = |name: &str| {
            input[name]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("Missing token field"))
        };
        ensure!(
            field("grant_type")? == "authorization_code",
            "Unsupported grant type"
        );
        let verifier = field("code_verifier")?;
        ensure!(
            (43..=128).contains(&verifier.len())
                && verifier
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b)),
            "Invalid verifier"
        );
        let (execute, issued) = {
            let mut db = self
                .db
                .lock()
                .map_err(|_| anyhow::anyhow!("Connection storage unavailable"))?;
            let tx = db.transaction()?;
            let code: String = tx.query_row(
                "SELECT value FROM oauth_codes WHERE hash=?1",
                [hash(field("code")?)],
                |r| r.get(0),
            )?;
            let code: Code = serde_json::from_str(&code)?;
            ensure!(
                code.expires_at > now()
                    && code.client_id == field("client_id")?
                    && code.redirect_uri == field("redirect_uri")?
                    && code.resource == field("resource")?
                    && code.challenge
                        == URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
                "Invalid authorization code"
            );
            tx.execute(
                "DELETE FROM oauth_codes WHERE hash=?1",
                [hash(field("code")?)],
            )?;
            // The code is spent only if the connection is stored with it.
            let issued = issue_in(
                &tx,
                code.name,
                code.projects,
                code.execute,
                Some(code.resource),
            )?;
            tx.commit()?;
            (code.execute, issued)
        };
        Ok(
            json!({"access_token":issued["token"],"token_type":"Bearer","expires_in":MAX_AGE,"scope":if execute {"read execute"}else{"read"}}),
        )
    }
}
impl EngineRpc {
    pub(crate) fn mcp_oauth(&self, params: Value) -> Result<RpcReply, RpcError> {
        let access = self.mcp_access.as_ref().ok_or_else(denied)?;
        let result = match params["action"].as_str() {
            Some("register") => access.register(&params["input"]),
            Some("client") => access
                .client(
                    params["clientId"].as_str().unwrap_or(""),
                    params["redirectUri"].as_str().unwrap_or(""),
                )
                .and_then(|c| Ok(serde_json::to_value(c)?)),
            Some("exchange") => access.exchange(&params["input"]),
            Some("ask") => access.ask(&params["request"]),
            Some("asked") => Ok(access.asked(params["waiting"].as_str().unwrap_or(""))),
            _ => return Err(denied()),
        };
        RpcReply::value(&result.map_err(|_| RpcError::BadParams("Invalid OAuth request".into()))?)
    }
}

impl Access {
    pub(crate) fn retire_session(&self, chat: &str) {
        if let Ok(mut agents) = self.agents.lock() {
            agents.retain(|_, (_, origin)| origin != chat);
        }
    }
    pub(crate) fn bound_grant(&self, chat: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Connection storage unavailable"))?
            .query_row(
                "SELECT grant_id FROM external_chats WHERE chat=?1",
                [chat],
                |r| r.get(0),
            )
            .optional()?)
    }
    pub(crate) fn check_run(
        &self,
        chat: &str,
        request: &zuse_protocol::RunRequest,
        workspace: Option<&WorkspaceHost>,
        device: &str,
    ) -> Result<()> {
        let Some(id) = self.bound_grant(chat)? else {
            return Ok(());
        };
        let grant = self.by_id(&id)?;
        ensure!(
            grant.execute
                && request.sandbox == SandboxLevel::WorkspaceWrite
                && !request.auto_approve,
            "This external connection requires normal approvals"
        );
        let workspace =
            workspace.ok_or_else(|| anyhow::anyhow!("Conversation workspace unavailable"))?;
        let chat = workspace
            .chat(chat)?
            .ok_or_else(|| anyhow::anyhow!("Conversation unavailable"))?;
        ensure!(
            chat.device_id == device
                && chat
                    .space_id
                    .as_ref()
                    .is_some_and(|id| grant.projects.contains(id)),
            "Conversation is outside this connection's projects"
        );
        let space = workspace
            .space(chat.space_id.as_deref().unwrap_or(""))?
            .ok_or_else(|| anyhow::anyhow!("Project unavailable"))?;
        ensure!(
            space.device_id == device
                && std::fs::canonicalize(&request.cwd)?
                    .starts_with(std::fs::canonicalize(space.path)?),
            "Conversation folder is outside this connection's project"
        );
        Ok(())
    }
    pub(crate) fn without_tools(&self) -> Self {
        Self {
            tools: None,
            ..self.clone()
        }
    }
    fn bind(&self, chat: &str, grant: &str) -> Result<()> {
        self.db.lock().map_err(|_| anyhow::anyhow!("Connection storage unavailable"))?.execute(
            "INSERT INTO external_chats VALUES (?1,?2) ON CONFLICT(chat) DO UPDATE SET grant_id=excluded.grant_id", params![chat,grant])?;
        Ok(())
    }
    fn by_id(&self, id: &str) -> Result<Grant> {
        let value: String = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Connection storage unavailable"))?
            .query_row("SELECT value FROM grants WHERE id=?1", [id], |r| r.get(0))?;
        let grant: Grant = serde_json::from_str(&value)?;
        ensure!(grant.expires_at > now(), "Connection expired");
        Ok(grant)
    }
    /// A revoked or unreadable binding must keep the agent restricted, never fall back.
    pub(crate) fn session_token(&self, chat: &str) -> Option<String> {
        let binding = self.db.lock().ok().and_then(|db| {
            db.query_row(
                "SELECT grant_id FROM external_chats WHERE chat=?1",
                [chat],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
        });
        let grant = match binding {
            Some(None) => return None,
            Some(Some(grant)) => grant,
            None => return Some("unavailable".into()),
        };
        if self.by_id(&grant).is_err() {
            return Some("revoked".into());
        }
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let mut agents = match self.agents.lock() {
            Ok(agents) => agents,
            Err(_) => return Some("unavailable".into()),
        };
        agents.retain(|_, (_, owner)| owner != chat);
        if agents.len() >= 1024 {
            return Some("unavailable".into());
        }
        agents.insert(token.clone(), (grant, chat.into()));
        Some(token)
    }
}
impl EngineRpc {
    pub(crate) async fn external_mcp_operation(&self, params: Value) -> Result<RpcReply, RpcError> {
        let access = self.mcp_access.as_ref().ok_or_else(denied)?;
        let token = params["token"].as_str().ok_or_else(denied)?;
        let (id, origin) = access
            .agents
            .lock()
            .map_err(|_| denied())?
            .get(token)
            .cloned()
            .ok_or_else(denied)?;
        if !self.sessions.turn_in_flight(&origin) {
            return Err(denied());
        }
        let grant = access.by_id(&id).map_err(|_| denied())?;
        let method = params["method"].as_str().ok_or_else(denied)?;
        let scoped = Scoped {
            engine: self.clone(),
            access: access.without_tools(),
            token: String::new(),
            grant,
        };
        scoped
            .handle(method, params.get("params").cloned().unwrap_or(json!({})))
            .await
    }
}

#[cfg(test)]
pub(in crate::rpc) mod tests {
    use super::*;
    use crate::{EngineCore, EngineProfile};

    async fn fixture() -> (tempfile::TempDir, EngineCore) {
        let dir = tempfile::tempdir().unwrap();
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(dir.path()).unwrap(),
            Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        for (id, device) in [
            ("allowed", core.device_id.as_str()),
            ("hidden", core.device_id.as_str()),
            ("remote", "another-computer"),
        ] {
            let path = dir.path().join(id);
            std::fs::create_dir(&path).unwrap();
            core.workspace
                .create_space(id, device, path.to_str().unwrap(), Some(id.into()), false)
                .unwrap();
        }
        for (id, project) in [("visible-chat", "allowed"), ("hidden-chat", "hidden")] {
            core.workspace
                .create_chat(id, Some(project), None, None, None)
                .unwrap();
        }
        {
            let mut spaces = core.workspace.watch_spaces();
            spaces.wait_for(|rows| rows.len() == 3).await.unwrap();
            let mut chats = core.workspace.watch_chats();
            chats.wait_for(|rows| rows.len() == 2).await.unwrap();
        }
        (dir, core)
    }
    fn scoped(core: &EngineCore, execute: bool) -> Scoped {
        let engine = core.rpc_service().as_ref().clone();
        let access = engine.mcp_access.as_ref().unwrap().clone();
        let issued = issue_in(
            &access.db.lock().unwrap(),
            "Test app".into(),
            BTreeSet::from(["allowed".into()]),
            execute,
            None,
        )
        .unwrap();
        let token = issued["token"].as_str().unwrap().to_owned();
        let grant = access.get(&token).unwrap();
        Scoped {
            engine,
            access,
            token,
            grant,
        }
    }
    async fn first(scoped: &Scoped, method: &str) -> Value {
        let RpcReply::Stream(mut stream) = scoped.handle(method, json!({})).await.unwrap() else {
            panic!("expected a watch")
        };
        stream.next().await.unwrap()
    }

    #[tokio::test]
    async fn readonly_connection_filters_discovery_and_denies_writes_and_other_chats() {
        let (_dir, core) = fixture().await;
        let scoped = scoped(&core, false);
        assert_eq!(
            first(&scoped, methods::WATCH_SPACES)
                .await
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let chats = first(&scoped, methods::WATCH_CHATS).await;
        assert_eq!(chats.as_array().unwrap().len(), 1);
        assert_eq!(chats[0]["id"], "visible-chat");
        for (method, params) in [
            (methods::WATCH_DOC_MESSAGES, json!({"chatId":"hidden-chat"})),
            (
                methods::QUEUE_MESSAGE,
                json!({"chatId":"visible-chat","text":"do work"}),
            ),
            (
                methods::MUTATE,
                json!({"op":"renameChat","chatId":"visible-chat","title":"changed"}),
            ),
            (
                methods::LOCAL_DEVICE,
                json!({"targetDeviceId":"another-computer"}),
            ),
            (
                "ReadWorkspaceFile",
                json!({"chatId":"visible-chat","path":"/etc/passwd"}),
            ),
            (MANAGE, json!({"action":"list"})),
        ] {
            assert!(scoped.handle(method, params).await.is_err(), "{method}");
        }
        let result = scoped.engine.external_mcp(json!({"token":scoped.token,"request":{"jsonrpc":"2.0","id":1,"method":"tools/list"}})).await.unwrap();
        let RpcReply::Value(result) = result else {
            panic!()
        };
        assert!(
            result["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| !WRITE_TOOLS.contains(&t["name"].as_str().unwrap()))
        );
        let RpcReply::Value(read) = scoped.engine.external_mcp(json!({"token":scoped.token,"request":{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"read_chat","arguments":{"chat":"visible-chat"}}}})).await.unwrap() else { panic!() };
        assert_ne!(read["result"]["isError"], true, "{read}");
        assert!(scoped.engine.external_mcp(json!({"token":scoped.token,"request":{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"respond_to_input","arguments":{"chat":"visible-chat"}}}})).await.is_err());
        // Saved tool output is readable for granted chats only.
        let blob = |chat: &str| json!({"blobRef":format!("{chat}/part"),"offset":0});
        assert!(matches!(
            scoped
                .handle(methods::FETCH_TOOL_BLOB, blob("hidden-chat"))
                .await,
            Err(RpcError::Capability(_))
        ));
        assert!(!matches!(
            scoped
                .handle(methods::FETCH_TOOL_BLOB, blob("visible-chat"))
                .await,
            Err(RpcError::Capability(_))
        ));
        core.shutdown().await;
    }

    #[tokio::test]
    async fn execution_connection_cannot_escape_its_project_or_raise_permissions() {
        let (dir, core) = fixture().await;
        let scoped = scoped(&core, true);
        // Stopping the owner's conversation does not put it under this connection.
        scoped
            .handle(
                methods::QUEUE_COMMAND,
                json!({"chatId":"visible-chat","command":{"kind":"interrupt"}}),
            )
            .await
            .unwrap();
        assert_eq!(scoped.access.bound_grant("visible-chat").unwrap(), None);
        let config =
            json!({"harness":"mock","model":null,"reasoning":null,"sandbox":"workspace-write"});
        let valid = json!({"op":"createChat","chatId":"new-chat","deviceId":core.device_id,"spaceId":"allowed","config":config});
        for patch in [
            json!({"spaceId":"hidden"}),
            json!({"spaceId":"remote"}),
            json!({"cwd":dir.path().to_str().unwrap()}),
            json!({"deviceId":"another-computer"}),
            json!({"config":{"harness":"mock","sandbox":"danger-full-access"}}),
            json!({"parentChatId":"hidden-chat"}),
        ] {
            let mut params = valid.clone();
            for (key, value) in patch.as_object().unwrap() {
                params[key] = value.clone();
            }
            assert!(scoped.handle(methods::MUTATE, params).await.is_err());
        }
        scoped.handle(methods::MUTATE, valid).await.unwrap();
        assert_eq!(
            core.workspace
                .chat("new-chat")
                .unwrap()
                .unwrap()
                .space_id
                .as_deref(),
            Some("allowed")
        );
        let mut stronger = config;
        stronger["sandbox"] = json!("danger-full-access");
        scoped
            .engine
            .handle(
                methods::MUTATE,
                json!({"op":"setChatConfig","chatId":"new-chat","config":stronger}),
            )
            .await
            .unwrap();
        assert!(
            scoped
                .handle(
                    methods::QUEUE_MESSAGE,
                    json!({"chatId":"new-chat","text":"continue"})
                )
                .await
                .is_err()
        );
        assert!(
            scoped
                .handle(
                    methods::MUTATE,
                    json!({"op":"setChatCwd","chatId":"new-chat","cwd":"/tmp"})
                )
                .await
                .is_err()
        );
        core.shutdown().await;
    }

    #[tokio::test]
    async fn revocation_closes_existing_watches_and_persists_without_plaintext_tokens() {
        let (dir, core) = fixture().await;
        let scoped = scoped(&core, false);
        let RpcReply::Stream(mut watch) = scoped
            .handle(methods::WATCH_CHATS, json!({}))
            .await
            .unwrap()
        else {
            panic!()
        };
        watch.next().await.unwrap();
        let reopened =
            Access::open(EngineProfile::local(dir.path()).unwrap().store_root()).unwrap();
        assert!(reopened.get(&scoped.token).is_ok());
        scoped
            .access
            .revoke(&scoped.grant.id, &BTreeSet::new())
            .unwrap();
        assert!(watch.next().await.is_none());
        assert!(reopened.get(&scoped.token).is_err());
        assert!(
            scoped
                .handle(methods::LOCAL_DEVICE, json!({}))
                .await
                .is_err()
        );
        let profile = EngineProfile::local(dir.path()).unwrap();
        let store_root = profile.store_root();
        let db_path = store_root.join("mcp-connections.sqlite");
        let wal_path = store_root.join("mcp-connections.sqlite-wal");
        if wal_path.exists() {
            let wal_bytes = std::fs::read(&wal_path).unwrap();
            assert!(
                !wal_bytes
                    .windows(scoped.token.len())
                    .any(|v| v == scoped.token.as_bytes())
            );
        }
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                .unwrap();
        }
        let bytes = std::fs::read(&db_path).unwrap();
        assert!(
            !bytes
                .windows(scoped.token.len())
                .any(|v| v == scoped.token.as_bytes())
        );
        core.shutdown().await;
    }

    pub(in crate::rpc) struct HeldRun(
        pub(in crate::rpc) tokio::sync::mpsc::UnboundedSender<zuse_protocol::RunRequest>,
        pub(in crate::rpc) HarnessId,
        pub(in crate::rpc) bool,
    );
    #[async_trait]
    impl zuse_providers::Harness for HeldRun {
        fn id(&self) -> HarnessId {
            self.1
        }
        fn display_name(&self) -> &str {
            "Held test run"
        }
        fn supports_steering(&self) -> bool {
            self.2
        }
        fn steering_mode(&self) -> zuse_protocol::SteeringMode {
            zuse_protocol::SteeringMode::TurnBoundary
        }
        fn stops_turn_in_place(&self) -> bool {
            self.2
        }
        fn deterministic_turn_end(&self) -> bool {
            self.2
        }
        fn reasoning_levels(&self) -> &[zuse_protocol::ReasoningLevel] {
            &[]
        }
        async fn models(&self) -> Result<Vec<zuse_protocol::Model>, zuse_providers::HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            request: zuse_protocol::RunRequest,
            _controls: zuse_providers::RunControls,
        ) -> Result<
            BoxStream<'static, Result<AgentEvent, zuse_providers::HarnessError>>,
            zuse_providers::HarnessError,
        > {
            let cwd = request.cwd.clone();
            self.0.send(request).unwrap();
            if self.2 {
                let events: Vec<Result<AgentEvent, zuse_providers::HarnessError>> = vec![
                    Ok(AgentEvent::SessionStarted {
                        harness: self.1,
                        model: "test".into(),
                        tools: vec![],
                        cwd,
                        session_id: "warm-session".into(),
                        assistant_message_id: uuid::Uuid::new_v4().to_string(),
                    }),
                    Ok(AgentEvent::Done {
                        status: zuse_protocol::DoneStatus::Completed,
                        result: None,
                        error: None,
                        session_id: Some("warm-session".into()),
                    }),
                ];
                return Ok(futures::stream::iter(events)
                    .chain(futures::stream::pending())
                    .boxed());
            }
            Ok(futures::stream::pending().boxed())
        }
    }

    #[tokio::test]
    async fn launched_agents_inherit_scope_and_accept_followups_without_answering_approvals() {
        let (_dir, core) = fixture().await;
        let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
        core.registry
            .register(Arc::new(HeldRun(sent, HarnessId::Mock, false)));
        core.sessions.set_ipc_port(1);
        let scoped = scoped(&core, true);
        let config =
            json!({"harness":"mock","model":null,"reasoning":null,"sandbox":"workspace-write"});
        scoped.handle(methods::MUTATE,json!({"op":"createChat","chatId":"worker","spaceId":"allowed","deviceId":core.device_id,"config":config})).await.unwrap();
        let project = scoped.project("allowed").unwrap();
        let request: zuse_protocol::RunRequest = serde_json::from_value(json!({"prompt":"hold","harness":"mock","cwd":project.path,"sandbox":"workspace-write"})).unwrap();
        scoped.handle(methods::QUEUE_COMMAND,json!({"chatId":"worker","command":{"kind":"run","request":request,"messageId":"first"}})).await.unwrap();
        let run = tokio::time::timeout(Duration::from_secs(10), received.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(run.sandbox, SandboxLevel::WorkspaceWrite);
        assert!(!run.auto_approve);
        let token = run.mcp.unwrap().env["ZUSE_EXTERNAL_MCP_TOKEN"].clone();
        let agent = zuse_mcp::Tools::new(Arc::new(
            zuse_mcp::Zuse::with_client(
                zuse_rpc::memory_client(core.rpc_service()),
                zuse_mcp::Origin {
                    chat_id: Some("worker".into()),
                    device_id: Some(core.device_id.clone()),
                },
            )
            .with_external_context(Some(token.clone())),
        ));
        assert!(agent.call("list_projects", json!({})).await.is_ok());
        assert!(
            agent
                .call("read_chat", json!({"chat":"hidden-chat"}))
                .await
                .is_err()
        );
        assert!(!agent.has("respond_to_input"));
        assert!(
            agent
                .call("create_chat", json!({"project":"hidden"}))
                .await
                .is_err()
        );
        scoped
            .handle(
                methods::QUEUE_MESSAGE,
                json!({"chatId":"worker","text":"follow up"}),
            )
            .await
            .unwrap();
        let mut stronger = request;
        stronger.sandbox = SandboxLevel::DangerFullAccess;
        assert!(
            scoped
                .access
                .check_run("worker", &stronger, Some(&core.workspace), &core.device_id)
                .is_err()
        );
        scoped
            .access
            .revoke(&scoped.grant.id, &BTreeSet::new())
            .unwrap();
        assert!(agent.call("list_projects", json!({})).await.is_err());
        let _ = core.sessions.interrupt("worker").await;
        core.shutdown().await;
    }

    #[tokio::test]
    async fn desktop_management_action_reuses_browser_and_returns_owner_link_only_on_request() {
        let (dir, core) = fixture().await;
        std::fs::write(dir.path().join("index.html"), "fixture").unwrap();
        let owner = crate::browser_access::Owner::new(
            dir.path(),
            core.device_id.clone(),
            core.pairings.clone(),
        );
        let access = owner.control();
        let rpc = Arc::new(
            (*core.rpc_service())
                .clone()
                .with_browser_access(access.clone()),
        );
        let status = access
            .start(
                crate::browser_access::Start {
                    listen: "127.0.0.1:0".parse().unwrap(),
                    public_origin: None,
                    tls_cert: None,
                    tls_key: None,
                    assets: Some(dir.path().into()),
                },
                rpc.clone(),
            )
            .await
            .unwrap();
        for _ in 0..2 {
            let RpcReply::Value(value) = rpc
                .handle(
                    zuse_rpc::methods::START_BROWSER_ACCESS,
                    json!({"openMcp":true}),
                )
                .await
                .unwrap()
            else {
                panic!("Expected management link")
            };
            let link = value["mcpManagementUrl"].as_str().unwrap();
            assert!(link.starts_with(&format!(
                "{}/mcp/connect#token=",
                status.origin.as_deref().unwrap()
            )));
            assert_eq!(access.status().await.listen, status.listen);
        }
        let RpcReply::Value(value) = rpc
            .handle(zuse_rpc::methods::BROWSER_ACCESS_STATUS, json!({}))
            .await
            .unwrap()
        else {
            panic!("Expected status")
        };
        assert!(value.get("mcpManagementUrl").is_none());
        assert!(!value.to_string().contains("#token="));
        access.stop().await;
        core.shutdown().await;
    }

    #[tokio::test]
    async fn http_oauth_consent_scoped_tools_and_revocation_work_together() {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let (dir, core) = fixture().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let resource = format!("{base}/mcp");
        let owner = "o".repeat(64);
        let shutdown = tokio_util::sync::CancellationToken::new();
        let stopped = shutdown.clone();
        let browser =
            zuse_serve::BrowserServer::new(core.rpc_service(), owner.clone(), None).unwrap();
        let assets = dir.path().to_owned();
        let server = tokio::spawn(async move {
            browser
                .serve_with_shutdown(listener, assets, None, stopped.cancelled_owned())
                .await
                .unwrap()
        });
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let metadata: Value = http
            .get(format!("{base}/.well-known/oauth-protected-resource/mcp"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(metadata["resource"], resource);
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
        let unauthorized = http
            .post(&resource)
            .header("cookie", format!("zuse_session={owner}"))
            .json(&request)
            .send()
            .await
            .unwrap();
        assert_eq!(unauthorized.status(), 401);
        assert!(unauthorized.headers().contains_key("www-authenticate"));
        assert_eq!(
            http.post(&resource)
                .header("origin", "https://other.example")
                .json(&request)
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        let client: Value = http.post(format!("{base}/mcp/oauth/register")).json(&json!({"client_name":"Test app","redirect_uris":["http://127.0.0.1:1234/callback"]})).send().await.unwrap().json().await.unwrap();
        let verifier = "v".repeat(43);
        let auth = json!({"client_id":client["client_id"],"redirect_uri":"http://127.0.0.1:1234/callback","response_type":"code","resource":resource,"scope":"read execute","code_challenge_method":"S256","code_challenge":URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),"state":"roundtrip"});
        let form = [
            ("request", serde_json::to_string(&auth).unwrap()),
            ("project_0", "allowed".into()),
        ];
        let no_owner = http
            .post(format!("{base}/mcp/oauth/authorize"))
            .header("origin", &base)
            .form(&form)
            .send()
            .await
            .unwrap();
        assert_eq!(no_owner.status(), 403);
        let approved = http
            .post(format!("{base}/mcp/oauth/authorize"))
            .header("origin", &base)
            .bearer_auth(&owner)
            .form(&form)
            .send()
            .await
            .unwrap();
        assert_eq!(approved.status(), 303);
        let target = url::Url::parse(approved.headers()["location"].to_str().unwrap()).unwrap();
        let query: HashMap<_, _> = target.query_pairs().into_owned().collect();
        assert_eq!(query["state"], "roundtrip");
        let token: Value = http.post(format!("{base}/mcp/oauth/token")).form(&json!({"client_id":client["client_id"],"redirect_uri":auth["redirect_uri"],"resource":resource,"code":query["code"],"code_verifier":verifier,"grant_type":"authorization_code"})).send().await.unwrap().json().await.unwrap();
        assert_eq!(token["scope"], "read");
        let bearer = token["access_token"].as_str().unwrap();
        let forbidden = http.post(&resource).bearer_auth(bearer).json(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"create_chat","arguments":{"project":"allowed"}}})).send().await.unwrap();
        assert_eq!(forbidden.status(), 403);
        assert!(!forbidden.headers().contains_key("www-authenticate"));
        let tools: Value = http
            .post(&resource)
            .bearer_auth(bearer)
            .json(&request)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            tools["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["name"] == "read_chat")
        );
        assert!(
            tools["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .all(|tool| tool["name"] != "create_chat")
        );
        let projects: Value = http.post(&resource).bearer_auth(bearer).json(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_projects"}})).send().await.unwrap().json().await.unwrap();
        assert_ne!(projects["result"]["isError"], true, "{projects}");
        let id = core
            .rpc_service()
            .mcp_access
            .as_ref()
            .unwrap()
            .get(bearer)
            .unwrap()
            .id;
        let revoked = http
            .post(format!("{base}/mcp/connect"))
            .header("origin", &base)
            .bearer_auth(&owner)
            .form(&[("id", id)])
            .send()
            .await
            .unwrap();
        assert_eq!(revoked.status(), 303);
        assert_eq!(
            http.post(&resource)
                .bearer_auth(bearer)
                .json(&request)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        shutdown.cancel();
        server.await.unwrap();
        core.shutdown().await;
    }

    #[tokio::test]
    async fn an_external_connection_cannot_take_over_an_unscoped_idle_runtime() {
        let (_dir, core) = fixture().await;
        let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
        core.registry
            .register(Arc::new(HeldRun(sent, HarnessId::Mock, true)));
        core.sessions.set_ipc_port(1);
        let service = core.rpc_service();
        service.handle(methods::MUTATE,json!({"op":"createChat","chatId":"normal","deviceId":core.device_id,"spaceId":"allowed","config":{"harness":"mock","sandbox":"workspace-write"}})).await.unwrap();
        let project = core.workspace.space("allowed").unwrap().unwrap();
        service.handle(methods::QUEUE_COMMAND,json!({"chatId":"normal","command":{"kind":"run","messageId":"owner-turn","request":{"prompt":"hold","harness":"mock","cwd":project.path,"sandbox":"workspace-write"}}})).await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), received.recv())
            .await
            .unwrap()
            .unwrap();
        let mut sessions = core.sessions.watch_sessions();
        tokio::time::timeout(
            Duration::from_secs(10),
            sessions.wait_for(|rows| {
                rows.iter().any(|row| {
                    row.chat_id == "normal" && row.status == zuse_protocol::SessionStatus::Idle
                })
            }),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(core.sessions.has_run("normal"));
        assert!(!core.sessions.turn_in_flight("normal"));
        let external = scoped(&core, true);
        assert!(
            external
                .handle(
                    methods::QUEUE_MESSAGE,
                    json!({"chatId":"normal","text":"take over"})
                )
                .await
                .is_err()
        );
        let _ = core.sessions.interrupt("normal").await;
        core.shutdown().await;
    }

    #[test]
    fn oauth_codes_bind_client_redirect_resource_and_pkce_and_are_single_use() {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let dir = tempfile::tempdir().unwrap();
        let access = Access::open(dir.path()).unwrap();
        let client = access.register(&json!({"client_name":"Test app","redirect_uris":["http://127.0.0.1:1234/callback"]})).unwrap();
        let verifier = "v".repeat(43);
        let request = json!({"client_id":client["client_id"],"redirect_uri":"http://127.0.0.1:1234/callback","response_type":"code","code_challenge_method":"S256","code_challenge":URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),"resource":"http://localhost:27656/mcp"});
        let code = access
            .authorize(&json!({"request":request,"projects":["allowed"]}))
            .unwrap();
        let input = json!({"client_id":client["client_id"],"grant_type":"authorization_code","redirect_uri":request["redirect_uri"],"resource":request["resource"],"code":code["code"],"code_verifier":verifier});
        for patch in [
            json!({"code_verifier":"x".repeat(43)}),
            json!({"client_id":"other"}),
            json!({"resource":"http://other/mcp"}),
            json!({"redirect_uri":"http://127.0.0.1:9999/callback"}),
        ] {
            let mut bad = input.clone();
            for (key, value) in patch.as_object().unwrap() {
                bad[key] = value.clone();
            }
            assert!(access.exchange(&bad).is_err());
        }
        let token = access.exchange(&input).unwrap();
        assert!(
            !access
                .get(token["access_token"].as_str().unwrap())
                .unwrap()
                .execute
        );
        assert!(access.exchange(&input).is_err());
        assert!(
            access
                .client(
                    client["client_id"].as_str().unwrap(),
                    "https://unregistered.example/callback"
                )
                .is_err()
        );
    }
}
