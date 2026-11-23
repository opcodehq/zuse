//! Shared plugin gateway for hosted plugins and this computer's local stdio
//! servers. Identity and policy are resolved by the engine.
use crate::{
    WorkspaceHost,
    account::{Account, AccountError},
};
use async_trait::async_trait;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use zuse_plugins::{
    PluginClient, PluginCredential, PluginCredentials, PluginError,
    local::{self, LocalServers},
};
use zuse_protocol::plugins::{
    MovedPlugin, PluginConnectionState, PluginRequest, PluginResponse, PluginReturnTo,
    PluginToolRequest, is_local_server, plugin_name_key,
};

#[async_trait]
impl PluginCredentials for Account {
    async fn current(&self) -> Result<PluginCredential, PluginError> {
        self.credential()
            .await
            .map(|c| PluginCredential {
                subject: c.subject,
                access_token: c.access_token,
            })
            .map_err(|e| match e {
                AccountError::SignedOut => PluginError::SignedOut,
                AccountError::Changed => PluginError::AccountChanged,
                // Keep the account's own reason (refresh failure, storage, ...).
                error => PluginError::Account(error.to_string()),
            })
    }
}

/// Runtime credentials are supplied by the enrolled guest, independently of WorkOS.
#[async_trait]
pub trait RuntimePlugins: Send + Sync {
    /// Cloud conversation tools use runtime-scoped durable admission.
    async fn orchestration(
        &self,
        _chat: &str,
        _request: &zuse_protocol::cloud_orchestration::Request,
    ) -> anyhow::Result<serde_json::Value> {
        anyhow::bail!("Cloud orchestration is unavailable on this host.")
    }

    async fn computer_tasks(
        &self,
        _chat: &str,
        _request: &zuse_protocol::computer_tasks::Request,
    ) -> anyhow::Result<serde_json::Value> {
        anyhow::bail!("Computer tasks are unavailable on this host.")
    }
    /// A setup chat's image configuration tools.
    async fn machine_setup(
        &self,
        _chat: &str,
        _request: &zuse_protocol::machine_setup::Request,
    ) -> anyhow::Result<serde_json::Value> {
        anyhow::bail!("Machine image setup is unavailable on this host.")
    }
    async fn tools(&self, request: &PluginToolRequest) -> anyhow::Result<serde_json::Value>;
}

#[derive(Clone)]
pub struct Plugins {
    account: Account,
    /// Hosted plugins live in the cloud API, the same service cloud chats ask
    /// for their tools, so a plugin connected here reaches every chat.
    api_origin: String,
    runtime: Arc<std::sync::RwLock<Option<Arc<dyn RuntimePlugins>>>>,
    workspace: WorkspaceHost,
    workspace_scope: Option<(String, String)>,
    bindings: Arc<Mutex<Connection>>,
    callback: Arc<tokio::sync::Mutex<Option<crate::plugin_callback::PluginCallback>>>,
    client: Arc<tokio::sync::Mutex<Option<(String, PluginClient)>>>,
    /// `None` where launching local commands is not allowed, such as hosted runtimes.
    local_root: Option<PathBuf>,
    computer_bridge: Arc<crate::computer_bridge::Connector>,
    local: Arc<tokio::sync::Mutex<Option<(String, Arc<LocalServers>)>>>,
    /// What each workspace had on the previous plugin service (the account
    /// API), read once per run so the Plugins page can offer Reconnect.
    previous: Arc<tokio::sync::Mutex<BTreeMap<(String, String), Vec<MovedPlugin>>>>,
}
impl Plugins {
    pub fn open(
        root: &Path,
        account: Account,
        api_origin: String,
        workspace: WorkspaceHost,
        local_servers: bool,
    ) -> anyhow::Result<Self> {
        let db = open_bindings(root)?;
        Ok(Self {
            account,
            api_origin,
            runtime: Arc::new(std::sync::RwLock::new(None)),
            workspace,
            workspace_scope: None,
            bindings: Arc::new(Mutex::new(db)),
            callback: Arc::new(tokio::sync::Mutex::new(None)),
            client: Arc::new(tokio::sync::Mutex::new(None)),
            computer_bridge: Arc::default(),
            local_root: local_servers.then(|| root.to_path_buf()),
            local: Arc::new(tokio::sync::Mutex::new(None)),
            previous: Arc::default(),
        })
    }
    pub fn with_workspace_scope(mut self, organization: &str, user: &str) -> Self {
        self.workspace_scope = Some((format!("organization:{organization}"), user.to_owned()));
        self
    }
    fn checked_scope(&self, subject: &str) -> Result<Option<&str>, PluginError> {
        match &self.workspace_scope {
            Some((tenant, user)) if user == subject => Ok(Some(tenant)),
            Some(_) => Err(PluginError::AccountChanged),
            None => Ok(None),
        }
    }
    /// One store per account; switching accounts stops the previous account's servers.
    async fn local(&self, subject: &str) -> Result<Arc<LocalServers>, PluginError> {
        let root = self.local_root.as_ref().ok_or(PluginError::Local(
            "Local MCP servers are not available on this computer.",
        ))?;
        let mut slot = self.local.lock().await;
        if let Some((owner, store)) = &*slot {
            if owner == subject {
                return Ok(store.clone());
            }
        }
        let store = Arc::new(LocalServers::new(
            root,
            subject,
            Arc::new(local_environment),
        ));
        *slot = Some((subject.to_owned(), store.clone()));
        Ok(store)
    }
    /// Local management never reaches the hosted API and only targets Personal.
    async fn local_request(
        &self,
        request: &PluginRequest,
        subject: &str,
    ) -> Result<Option<PluginResponse>, PluginError> {
        if !targets_local(request) {
            return Ok(None);
        }
        if request.tenant_id() != Some(format!("personal:{subject}").as_str()) {
            return Err(PluginError::Local(
                "Local servers belong to your personal workspace.",
            ));
        }
        let store = self.local(subject).await?;
        Ok(Some(match request {
            PluginRequest::AddLocalServer {
                request_id,
                name,
                url: Some(url),
                headers,
                ..
            } => {
                store
                    .add_url(request_id, name, url, headers.clone())
                    .await?
            }
            PluginRequest::AddLocalServer {
                request_id,
                name,
                command,
                args,
                env,
                ..
            } => {
                store
                    .add(request_id, name, command, args.clone(), env.clone())
                    .await?
            }
            PluginRequest::RemoveServer { plugin_id: id, .. }
            | PluginRequest::Disconnect {
                connection_id: id, ..
            } => store.remove(id).await?,
            PluginRequest::SetEnabled {
                connection_id,
                enabled,
                ..
            } => store.set_enabled(connection_id, *enabled).await?,
            _ => return Ok(None),
        }))
    }
    pub async fn start_computer_bridge(&self, label: &str) -> anyhow::Result<String> {
        let root = self
            .local_root
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Start this connector on a native computer"))?;
        self.computer_bridge
            .start(root, self.account.clone(), label)
            .await
    }
    pub async fn stop_computer_bridge(&self) -> anyhow::Result<()> {
        match &self.local_root {
            Some(root) => self.computer_bridge.stop(root).await,
            None => Ok(()),
        }
    }
    /// Engine shutdown: stop running commands; the connector resumes next start.
    pub async fn shutdown_computer_bridge(&self) {
        self.computer_bridge.shutdown().await;
    }
    /// Resume the connector this computer enabled before the engine restarted.
    pub async fn resume_computer_bridge(&self) {
        if let Some(root) = &self.local_root {
            self.computer_bridge
                .resume(root, self.account.clone())
                .await;
        }
    }
    /// Make this computer the chat's primary when it is enabled for the
    /// account; `None` otherwise.
    pub async fn claim_computer_primary(
        &self,
        account_id: &str,
        workspace: &str,
        chat: &str,
        command: Option<&str>,
    ) -> anyhow::Result<Option<String>> {
        let Some(root) = &self.local_root else {
            return Ok(None);
        };
        self.computer_bridge
            .claim_primary(root, &self.account, account_id, workspace, chat, command)
            .await
    }
    /// Report the folder a chat is synced into on this computer.
    pub async fn report_synced_checkout(
        &self,
        account_id: &str,
        workspace: &str,
        chat: &str,
    ) -> anyhow::Result<()> {
        let Some(root) = &self.local_root else {
            return Ok(());
        };
        self.computer_bridge
            .report_synced_checkout(root, &self.account, account_id, workspace, chat)
            .await
    }
    pub fn computer_bridge_status(&self) -> crate::computer_bridge::BridgeStatus {
        self.computer_bridge.status()
    }
    pub async fn orchestration(
        &self,
        chat_id: &str,
        request: &zuse_protocol::cloud_orchestration::Request,
    ) -> anyhow::Result<serde_json::Value> {
        let chat = self
            .workspace
            .chat(chat_id)?
            .ok_or_else(|| anyhow::anyhow!("Unknown chat"))?;
        anyhow::ensure!(
            self.workspace.is_host(chat_id) && !chat.archived,
            "Chat is unavailable"
        );
        if request.is_mutation() {
            anyhow::ensure!(
                chat.config.as_ref().is_some_and(|c| !c.plan),
                "Leave plan mode to change cloud conversations"
            );
        }
        let runtime = self
            .runtime
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Cloud orchestration requires a cloud chat"))?;
        runtime.orchestration(chat_id, request).await
    }
    pub async fn computer_tasks(
        &self,
        chat_id: &str,
        request: &zuse_protocol::computer_tasks::Request,
    ) -> anyhow::Result<serde_json::Value> {
        let chat = self
            .workspace
            .chat(chat_id)?
            .ok_or_else(|| anyhow::anyhow!("Unknown chat"))?;
        anyhow::ensure!(
            self.workspace.is_host(chat_id) && !chat.archived,
            "Chat is unavailable"
        );
        if matches!(
            request,
            zuse_protocol::computer_tasks::Request::Run { .. }
                | zuse_protocol::computer_tasks::Request::Command { .. }
        ) {
            anyhow::ensure!(
                chat.config.as_ref().is_some_and(|c| !c.plan),
                "Leave plan mode to run computer tasks"
            );
        }
        let runtime = self
            .runtime
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Computer tasks require a cloud chat"))?;
        runtime.computer_tasks(chat_id, request).await
    }
    pub async fn machine_setup(
        &self,
        chat_id: &str,
        request: &zuse_protocol::machine_setup::Request,
    ) -> anyhow::Result<serde_json::Value> {
        let chat = self
            .workspace
            .chat(chat_id)?
            .ok_or_else(|| anyhow::anyhow!("Unknown chat"))?;
        anyhow::ensure!(
            self.workspace.is_host(chat_id) && !chat.archived,
            "Chat is unavailable"
        );
        let runtime = self
            .runtime
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Machine image setup requires a cloud setup chat"))?;
        runtime.machine_setup(chat_id, request).await
    }

    pub fn set_runtime(&self, runtime: Arc<dyn RuntimePlugins>) {
        *self.runtime.write().unwrap_or_else(|e| e.into_inner()) = Some(runtime);
    }
    async fn client(&self, subject: &str) -> Result<PluginClient, PluginError> {
        let mut slot = self.client.lock().await;
        if let Some((owner, client)) = &*slot {
            if owner == subject {
                return Ok(client.clone());
            }
        }
        let client = PluginClient::new(
            &self.api_origin,
            Arc::new(BoundAccount {
                account: self.account.clone(),
                subject: subject.to_owned(),
            }),
        )
        .await?;
        *slot = Some((subject.to_owned(), client.clone()));
        Ok(client)
    }
    pub async fn request(&self, request: &PluginRequest) -> Result<PluginResponse, PluginError> {
        let cancel = self.account.session_cancellation();
        let credential = PluginCredentials::current(&self.account).await?;
        let scope = self.checked_scope(&credential.subject)?;
        // A workspace profile manages its workspace's plugins and the
        // account's personal ones (listed together in its snapshot).
        let personal = format!("personal:{}", credential.subject);
        if !targets_local(request)
            && request.tenant_id().is_some_and(|tenant| {
                tenant != personal && scope.is_some_and(|expected| expected != tenant)
            })
        {
            return Err(PluginError::InvalidWorkspace);
        }
        if let Some(response) = self.local_request(request, &credential.subject).await? {
            return Ok(response);
        }
        let client = self.client(&credential.subject).await?;
        let mut request = request.clone();
        if let PluginRequest::List { tenant_id } = &mut request {
            if tenant_id.is_none() {
                *tenant_id = Some(match scope {
                    Some(scope) => scope.to_owned(),
                    None => selected(
                        &self.bindings.lock().unwrap_or_else(|e| e.into_inner()),
                        &credential.subject,
                    )?,
                });
            }
        }
        if let PluginRequest::Connect { return_to, .. }
        | PluginRequest::AddServer { return_to, .. } = &mut request
        {
            if matches!(return_to, Some(PluginReturnTo::Desktop { .. })) {
                let mut callback = self.callback.lock().await;
                if callback.as_ref().is_none_or(|c| c.cancel.is_cancelled()) {
                    *callback = Some(
                        crate::plugin_callback::PluginCallback::start(
                            client.clone(),
                            cancel.clone(),
                        )
                        .await
                        .map_err(|_| PluginError::Unavailable)?,
                    );
                }
                *return_to = Some(PluginReturnTo::Desktop {
                    port: callback.as_ref().unwrap().port,
                });
            }
        }
        let mut response = client.request(&request, &cancel).await?;
        if let PluginResponse::Snapshot {
            tenants, tenant_id, ..
        } = &mut response
        {
            let mut available = match client.workspaces(&cancel).await {
                Ok(available) => available,
                Err(
                    error @ (PluginError::AccountChanged
                    | PluginError::SignedOut
                    | PluginError::Cancelled),
                ) => return Err(error),
                // Membership discovery is optional. Never replace a valid selected
                // snapshot with Personal when this ancillary endpoint is unavailable.
                Err(_) => tenants.clone(),
            };
            // Keep the authorized selected snapshot visible during API version skew.
            if !available.iter().any(|tenant| &tenant.id == tenant_id) {
                available.extend(
                    tenants
                        .iter()
                        .filter(|tenant| &tenant.id == tenant_id)
                        .cloned(),
                );
            }
            *tenants = available;
        }
        if let PluginResponse::Snapshot {
            tenant_id,
            catalog,
            connections,
            moved,
            ..
        } = &mut response
        {
            let previous = self.previous(&credential.subject, tenant_id).await;
            *moved = not_reconnected(previous, catalog, connections);
            if self.local_root.is_some()
                && (*tenant_id == personal || tenant_id.starts_with("organization:"))
            {
                // Local servers are personal: a workspace snapshot lists them
                // with the personal tenant that manages them. An unreadable
                // local file hides local rows; hosted plugins stay usable.
                let workspace = *tenant_id != personal;
                match self.local(&credential.subject).await?.snapshot().await {
                    Ok((local_catalog, mut local_connections)) => {
                        if workspace {
                            for row in &mut local_connections {
                                row.tenant_id = Some(personal.clone());
                                row.can_remove = true;
                            }
                            shadow_workspace_rows(connections, &local_connections);
                        }
                        catalog.splice(0..0, local_catalog);
                        connections.splice(0..0, local_connections);
                    }
                    Err(error) => tracing::warn!(%error, "local plugin servers unavailable"),
                }
            }
        }
        Ok(response)
    }
    /// Hosted plugins used to live on the account API. Its list (names
    /// only, never credentials) is read once per workspace and run, so
    /// plugins connected there can be connected again here. Unreachable or
    /// the same service: nothing to offer.
    async fn previous(&self, subject: &str, tenant: &str) -> Vec<MovedPlugin> {
        let legacy = self.account.api_url();
        if same_origin(legacy, &self.api_origin) {
            return Vec::new();
        }
        let key = (subject.to_owned(), tenant.to_owned());
        let mut cache = self.previous.lock().await;
        if let Some(previous) = cache.get(&key) {
            return previous.clone();
        }
        let read = async {
            let client = PluginClient::new(
                legacy,
                Arc::new(BoundAccount {
                    account: self.account.clone(),
                    subject: subject.to_owned(),
                }),
            )
            .await?;
            let request = PluginRequest::List {
                tenant_id: Some(tenant.to_owned()),
            };
            client
                .request(&request, &self.account.session_cancellation())
                .await
        };
        let previous = match tokio::time::timeout(PREVIOUS_LIST_DEADLINE, read).await {
            Ok(Ok(PluginResponse::Snapshot {
                tenant_id,
                catalog,
                connections,
                ..
            })) if tenant_id == tenant => previous_plugins(&catalog, &connections),
            Ok(Ok(_)) => Vec::new(),
            Ok(Err(error)) => {
                tracing::info!(%error, "previous plugin list unavailable");
                Vec::new()
            }
            Err(_) => Vec::new(),
        };
        cache.insert(key, previous.clone());
        previous
    }
    pub async fn select_workspace(
        &self,
        request: &PluginRequest,
    ) -> Result<PluginResponse, PluginError> {
        let PluginRequest::List {
            tenant_id: Some(tenant),
        } = request
        else {
            return Err(PluginError::InvalidWorkspace);
        };
        let cancel = self.account.session_cancellation();
        let credential = PluginCredentials::current(&self.account).await?;
        // Authorize and validate the returned workspace before saving a preference.
        let response = self.request(request).await?;
        let PluginResponse::Snapshot { tenant_id, .. } = &response else {
            return Err(PluginError::InvalidResponse);
        };
        if tenant_id != tenant || cancel.is_cancelled() {
            return Err(PluginError::AccountChanged);
        }
        let db = self.bindings.lock().unwrap_or_else(|e| e.into_inner());
        db.execute("INSERT INTO preferences(subject,tenant) VALUES (?1,?2) ON CONFLICT(subject) DO UPDATE SET tenant=excluded.tenant", params![credential.subject,tenant]).map_err(|_| PluginError::Unavailable)?;
        Ok(response)
    }
    pub async fn tools(
        &self,
        chat_id: &str,
        request: &PluginToolRequest,
    ) -> anyhow::Result<serde_json::Value> {
        let chat = self
            .workspace
            .chat(chat_id)?
            .ok_or_else(|| anyhow::anyhow!("Unknown plugin session."))?;
        if !self.workspace.is_host(chat_id) {
            anyhow::bail!("Plugin requests must run on the session's host.");
        }
        // External calls follow the session's tool policy. Discovery remains available
        // in plan-mode sessions; callers cannot supply a permission override.
        let permitted = chat.config.as_ref().is_some_and(|c| !c.plan);
        if request.invokes_external_tool() && !permitted {
            return Err(PluginError::PermissionRequired.into());
        }
        let runtime = self
            .runtime
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(runtime) = runtime {
            return runtime.tools(request).await;
        }
        let cancel = self.account.session_cancellation();
        let credential = self.account.credential().await?;
        let tenant = {
            let db = self.bindings.lock().unwrap_or_else(|e| e.into_inner());
            match self.checked_scope(&credential.subject)? {
                Some(scope) => {
                    bind_workspace_with_legacy(&db, chat_id, &credential.subject, scope, true)?
                }
                None => bind(&db, chat_id, &credential.subject)?,
            }
        };
        let workspace_chat = tenant.starts_with("organization:");
        // Local servers remain owned by this user/device, including org chats.
        let local = if self.local_root.is_some() {
            Some(self.local(&credential.subject).await?)
        } else {
            None
        };
        let hosted = async {
            self.client(&credential.subject)
                .await?
                .tools_in_tenant(&tenant, request, permitted, &cancel)
                .await
        };
        match request {
            PluginToolRequest::Schema { address } | PluginToolRequest::Call { address, .. }
                if local::owns_address(address) =>
            {
                let local = local.ok_or(PluginError::Local(
                    "This local server is not available in this session.",
                ))?;
                Ok(local.tools(request).await?)
            }
            PluginToolRequest::List | PluginToolRequest::Search { .. } if local.is_some() => {
                let local = local.as_ref().expect("local servers");
                let (hosted, found, names) = tokio::join!(hosted, local.tools(request), async {
                    // Local servers are personal and win over workspace plugins
                    // with the same name, like hosted personal plugins.
                    if !workspace_chat {
                        return Vec::new();
                    }
                    match local.snapshot().await {
                        Ok((_, rows)) => rows
                            .into_iter()
                            .filter(|row| row.enabled)
                            .map(|row| row.label)
                            .collect(),
                        Err(_) => Vec::new(),
                    }
                });
                Ok(merge(without_shadowed(hosted, &names), Some(found))?)
            }
            _ => Ok(hosted.await?),
        }
    }
}

/// Reading the previous service never holds up the Plugins page for long.
const PREVIOUS_LIST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

fn same_origin(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// One entry per plugin that had a usable or signed-out account there.
fn previous_plugins(
    catalog: &[zuse_protocol::plugins::PluginDefinition],
    connections: &[zuse_protocol::plugins::PluginConnection],
) -> Vec<MovedPlugin> {
    let mut previous: Vec<MovedPlugin> = Vec::new();
    for connection in connections {
        if matches!(connection.state, PluginConnectionState::Connecting)
            || is_local_server(&connection.plugin_id)
            || previous
                .iter()
                .any(|plugin| plugin.plugin_id == connection.plugin_id)
        {
            continue;
        }
        let definition = catalog
            .iter()
            .find(|definition| definition.id == connection.plugin_id);
        previous.push(MovedPlugin {
            plugin_id: connection.plugin_id.clone(),
            name: definition
                .map(|definition| definition.name.clone())
                .unwrap_or_else(|| connection.label.clone()),
            custom: definition.is_some_and(|definition| definition.custom),
        });
    }
    previous
}

/// Previous plugins with no connected account here yet. Catalog plugins
/// match by id; servers added by URL get new ids, so they match by name. An
/// account still signing in or needing sign-in keeps the Reconnect entry.
fn not_reconnected(
    previous: Vec<MovedPlugin>,
    catalog: &[zuse_protocol::plugins::PluginDefinition],
    connections: &[zuse_protocol::plugins::PluginConnection],
) -> Vec<MovedPlugin> {
    previous
        .into_iter()
        .filter(|plugin| {
            !connections.iter().any(|connection| {
                matches!(connection.state, PluginConnectionState::Connected)
                    && (connection.plugin_id == plugin.plugin_id
                        || (plugin.custom
                            && catalog.iter().any(|definition| {
                                definition.custom
                                    && definition.id == connection.plugin_id
                                    && definition.name.eq_ignore_ascii_case(&plugin.name)
                            })))
            })
        })
        .collect()
}

fn targets_local(request: &PluginRequest) -> bool {
    match request {
        PluginRequest::AddLocalServer { .. } => true,
        PluginRequest::RemoveServer { plugin_id: id, .. }
        | PluginRequest::Disconnect {
            connection_id: id, ..
        }
        | PluginRequest::SetEnabled {
            connection_id: id, ..
        } => is_local_server(id),
        _ => false,
    }
}

/// Marks workspace rows that a personal row with the same name overrides.
fn shadow_workspace_rows(
    connections: &mut [zuse_protocol::plugins::PluginConnection],
    personal: &[zuse_protocol::plugins::PluginConnection],
) {
    let names: std::collections::HashSet<String> = personal
        .iter()
        .map(|row| plugin_name_key(&row.label))
        .collect();
    for row in connections.iter_mut().filter(|row| row.owner == "organization") {
        row.shadowed |= names.contains(&plugin_name_key(&row.label));
    }
}

/// Drops hosted workspace discovery entries whose plugin name a personal
/// (local) server uses. Hosted entries name their `owner` and `plugin`/`label`.
fn without_shadowed(
    hosted: Result<serde_json::Value, PluginError>,
    personal: &[String],
) -> Result<serde_json::Value, PluginError> {
    if personal.is_empty() {
        return hosted;
    }
    let names: std::collections::HashSet<String> =
        personal.iter().map(|name| plugin_name_key(name)).collect();
    hosted.map(|value| match value {
        serde_json::Value::Array(entries) => serde_json::Value::Array(
            entries
                .into_iter()
                .filter(|entry| {
                    entry["owner"] != "workspace"
                        || !entry["plugin"]
                            .as_str()
                            .or(entry["label"].as_str())
                            .is_some_and(|name| names.contains(&plugin_name_key(name)))
                })
                .collect(),
        ),
        other => other,
    })
}

/// Discovery succeeds when either source answers; an error surfaces only when
/// neither contributed a result.
fn merge(
    hosted: Result<serde_json::Value, PluginError>,
    local: Option<Result<serde_json::Value, PluginError>>,
) -> Result<serde_json::Value, PluginError> {
    let mut results = vec![];
    for value in [
        hosted.as_ref().ok(),
        local.as_ref().and_then(|r| r.as_ref().ok()),
    ]
    .into_iter()
    .flatten()
    {
        results.extend(value.as_array().cloned().unwrap_or_default());
    }
    if results.is_empty() {
        if let Err(error) = hosted {
            return Err(error);
        }
        if let Some(Err(error)) = local {
            return Err(error);
        }
    }
    Ok(serde_json::Value::Array(results))
}

/// Local servers see the user's login-shell PATH, like other launched tools.
fn local_environment() -> BTreeMap<String, String> {
    let mut environment = local::base_environment();
    let mut paths: Vec<PathBuf> = environment
        .get("PATH")
        .map(|path| std::env::split_paths(path).collect())
        .unwrap_or_default();
    if let Some(shell) = zuse_providers::shell_env::login_shell_path() {
        paths.extend(std::env::split_paths(shell));
    }
    let mut seen = std::collections::HashSet::new();
    paths.retain(|path| !path.as_os_str().is_empty() && seen.insert(path.clone()));
    if let Some(path) = std::env::join_paths(paths)
        .ok()
        .and_then(|path| path.into_string().ok())
    {
        environment.insert("PATH".into(), path);
    }
    environment
}

fn open_bindings(root: &Path) -> anyhow::Result<Connection> {
    let db = Connection::open(root.join("plugin-sessions.sqlite"))?;
    db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS bindings(chat_id TEXT PRIMARY KEY, subject TEXT NOT NULL);")?;
    let has_tenant = db
        .prepare("PRAGMA table_info(bindings)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .any(|name| name == "tenant");
    if !has_tenant {
        db.execute_batch("ALTER TABLE bindings ADD COLUMN tenant TEXT;")?;
    }
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS preferences(subject TEXT PRIMARY KEY, tenant TEXT NOT NULL);",
    )?;
    Ok(db)
}
fn selected(db: &Connection, subject: &str) -> Result<String, PluginError> {
    db.query_row(
        "SELECT tenant FROM preferences WHERE subject=?1",
        [subject],
        |row| row.get(0),
    )
    .optional()
    .map(|tenant| tenant.unwrap_or_else(|| format!("personal:{subject}")))
    .map_err(|_| PluginError::Unavailable)
}
#[cfg(test)]
fn bind_workspace(
    db: &Connection,
    chat_id: &str,
    subject: &str,
    workspace: &str,
) -> anyhow::Result<String> {
    bind_workspace_with_legacy(db, chat_id, subject, workspace, false)
}
fn bind_workspace_with_legacy(
    db: &Connection,
    chat_id: &str,
    subject: &str,
    workspace: &str,
    owned_historical_chat: bool,
) -> anyhow::Result<String> {
    let tx = db.unchecked_transaction()?;
    tx.execute(
        "INSERT OR IGNORE INTO bindings(chat_id,subject,tenant) VALUES(?1,?2,?3)",
        params![chat_id, subject, workspace],
    )?;
    let (owner, tenant): (String, Option<String>) = tx.query_row(
        "SELECT subject,tenant FROM bindings WHERE chat_id=?1",
        [chat_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    anyhow::ensure!(owner == subject, "The plugin account changed.");
    let personal = format!("personal:{subject}");
    if owned_historical_chat && tenant.as_deref().is_none_or(|tenant| tenant == personal) {
        // Keep historical personal tools personal. Record which authenticated
        // workspace/user profile proved ownership; never rewrite its tenant.
        tx.execute_batch("CREATE TABLE IF NOT EXISTS legacy_workspace_bindings(chat_id TEXT NOT NULL,subject TEXT NOT NULL,workspace TEXT NOT NULL,tenant TEXT NOT NULL,PRIMARY KEY(chat_id,subject,workspace))")?;
        tx.execute(
            "INSERT OR IGNORE INTO legacy_workspace_bindings VALUES(?1,?2,?3,?4)",
            params![chat_id, subject, workspace, personal],
        )?;
        tx.commit()?;
        return Ok(personal);
    }
    anyhow::ensure!(
        tenant.as_deref() == Some(workspace),
        "This chat needs an explicit plugin workspace migration."
    );
    tx.commit()?;
    Ok(workspace.to_owned())
}
/// Binds a chat of a personal profile. New chats use Personal: the plugin
/// workspace selection no longer decides a chat's plugins (a workspace
/// profile binds its workspace instead, see `bind_workspace_with_legacy`).
/// Chats bound before keep their workspace, so earlier workspace chats keep
/// their tools, now joined by the account's personal plugins.
fn bind(db: &Connection, chat_id: &str, subject: &str) -> anyhow::Result<String> {
    let selected = format!("personal:{subject}");
    // The transaction also fences independent database readers during migration.
    let tx = db.unchecked_transaction()?;
    tx.execute(
        "INSERT OR IGNORE INTO bindings(chat_id,subject,tenant) VALUES (?1,?2,?3)",
        params![chat_id, subject, selected],
    )?;
    let (owner, tenant): (String, Option<String>) = tx.query_row(
        "SELECT subject,tenant FROM bindings WHERE chat_id=?1",
        [chat_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if owner != subject {
        return Err(PluginError::AccountChanged.into());
    }
    // Historical sessions used Personal. Never relabel one after a workspace switch.
    let tenant = tenant.unwrap_or_else(|| format!("personal:{owner}"));
    tx.execute(
        "UPDATE bindings SET tenant=?2 WHERE chat_id=?1 AND tenant IS NULL",
        params![chat_id, tenant],
    )?;
    tx.commit()?;
    Ok(tenant)
}
struct BoundAccount {
    account: Account,
    subject: String,
}
#[async_trait]
impl PluginCredentials for BoundAccount {
    async fn current(&self) -> Result<PluginCredential, PluginError> {
        let current = PluginCredentials::current(&self.account).await?;
        if current.subject != self.subject {
            return Err(PluginError::AccountChanged);
        }
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_rpc::RpcService;
    struct OrchestrationFixture(std::sync::atomic::AtomicUsize);
    #[async_trait]
    impl RuntimePlugins for OrchestrationFixture {
        async fn orchestration(
            &self,
            _: &str,
            _: &zuse_protocol::cloud_orchestration::Request,
        ) -> anyhow::Result<serde_json::Value> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(serde_json::json!({"accepted": true}))
        }
        async fn tools(&self, _: &PluginToolRequest) -> anyhow::Result<serde_json::Value> {
            anyhow::bail!("Not a plugin tool")
        }
    }

    #[tokio::test]
    async fn orchestration_preserves_plan_and_chat_availability_checks() {
        use zuse_protocol::cloud_orchestration::{Action, Request};
        let root = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(root.path()).unwrap(),
            Arc::new(crate::HarnessRegistry::new()),
            zuse_protocol::HarnessId::Mock,
            None,
        )
        .unwrap();
        let mut config: zuse_protocol::ChatConfig = serde_json::from_value(
            serde_json::json!({"harness":"mock","model":"fixture","sandbox":"workspace-write","plan":true}),
        ).unwrap();
        core.workspace
            .create_chat(
                "origin",
                None,
                Some(&core.device_id),
                Some(config.clone()),
                Some(root.path().to_string_lossy().into_owned()),
            )
            .unwrap();
        let fixture = Arc::new(OrchestrationFixture(std::sync::atomic::AtomicUsize::new(0)));
        core.plugins.set_runtime(fixture.clone());
        let read = Request {
            workspace_id: "target".into(),
            action: Action::Context,
        };
        core.plugins.orchestration("origin", &read).await.unwrap();
        let create: Request = serde_json::from_value(serde_json::json!({
            "workspaceId":"target", "action":{"type":"submit","request":{
                "commandId":"create-once", "sessionId":"new-session",
                "action":{"type":"create-session","title":"Delegated work"}
            }}
        }))
        .unwrap();
        assert!(core.plugins.orchestration("origin", &create).await.is_err());
        assert!(core.plugins.orchestration("missing", &read).await.is_err());
        assert_eq!(fixture.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        config.plan = false;
        core.workspace.set_chat_config("origin", &config).unwrap();
        core.plugins.orchestration("origin", &create).await.unwrap();
        core.workspace.set_chat_archived("origin", true).unwrap();
        assert!(core.plugins.orchestration("origin", &read).await.is_err());
        core.workspace.set_chat_archived("origin", false).unwrap();
        core.workspace
            .set_chat_host("origin", "other-device")
            .unwrap();
        assert!(core.plugins.orchestration("origin", &create).await.is_err());
        assert_eq!(fixture.0.load(std::sync::atomic::Ordering::SeqCst), 2);
        core.shutdown().await;
    }
    #[tokio::test]
    async fn orchestration_rpc_rejects_forged_origin_and_installation_credentials() {
        let root = tempfile::tempdir().unwrap();
        let profile = crate::EngineProfile::local(root.path()).unwrap();
        let store = profile.store_root().to_path_buf();
        let core = crate::EngineCore::assemble_with_profile(
            profile,
            Arc::new(crate::HarnessRegistry::new()),
            zuse_protocol::HarnessId::Mock,
            None,
        )
        .unwrap();
        let config = serde_json::from_value(serde_json::json!({
            "harness":"mock","model":"fixture","sandbox":"workspace-write","plan":false
        }))
        .unwrap();
        core.workspace
            .create_chat("origin", None, Some(&core.device_id), Some(config), None)
            .unwrap();
        let fixture = Arc::new(OrchestrationFixture(std::sync::atomic::AtomicUsize::new(0)));
        core.plugins.set_runtime(fixture.clone());
        let service = core.rpc_service();
        let request = serde_json::json!({"workspaceId":"target","action":{"type":"context"}});
        let token = core.zappers.grant("origin");
        let owner = std::fs::read_to_string(store.join("zappers/control-token")).unwrap();
        for (chat, credential) in [
            ("origin", "forged"),
            ("other", token.as_str()),
            ("origin", owner.as_str()),
        ] {
            let error = service
                .handle(
                    zuse_protocol::cloud_orchestration::METHOD,
                    serde_json::json!({"chatId":chat,"token":credential,"request":request}),
                )
                .await;
            assert!(
                matches!(error,Err(zuse_rpc::RpcError::Capability(ref code)) if code=="cloud_orchestration.unauthorized")
            );
        }
        assert_eq!(fixture.0.load(std::sync::atomic::Ordering::SeqCst), 0);
        service
            .handle(
                zuse_protocol::cloud_orchestration::METHOD,
                serde_json::json!({"chatId":"origin","token":token,"request":request}),
            )
            .await
            .unwrap();
        assert_eq!(fixture.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        core.shutdown().await;
    }
    #[test]
    fn session_binding_survives_restart_and_rejects_another_account() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugin-sessions.sqlite");
        let db = open_bindings(dir.path()).unwrap();
        bind(&db, "chat-a", "user-a").unwrap();
        bind(&db, "chat-b", "user-a").unwrap();
        drop(db);
        let db = Connection::open(path).unwrap();
        bind(&db, "chat-a", "user-a").unwrap();
        assert!(bind(&db, "chat-a", "user-b").is_err());
        bind(&db, "chat-c", "user-b").unwrap();
        assert!(bind(&db, "chat-b", "user-b").is_err());
    }
    #[test]
    fn app_workspace_overrides_preferences_without_relabeling_history() {
        let dir = tempfile::tempdir().unwrap();
        let db = open_bindings(dir.path()).unwrap();
        db.execute(
            "INSERT INTO preferences VALUES ('user','organization:wrong')",
            [],
        )
        .unwrap();
        assert_eq!(
            bind_workspace(&db, "new", "user", "organization:active").unwrap(),
            "organization:active"
        );
        assert!(bind_workspace(&db, "new", "user", "organization:other").is_err());
        assert!(bind_workspace(&db, "new", "someone-else", "organization:active").is_err());
        bind(&db, "historical", "user").unwrap();
        assert!(bind_workspace(&db, "historical", "user", "organization:active").is_err());
        db.execute("INSERT INTO bindings(chat_id,subject,tenant) VALUES('legacy-personal','user','personal:user')",[]).unwrap();
        assert_eq!(
            bind_workspace_with_legacy(&db, "legacy-personal", "user", "organization:active", true)
                .unwrap(),
            "personal:user"
        );
        let tenant: String = db
            .query_row(
                "SELECT tenant FROM bindings WHERE chat_id='legacy-personal'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tenant, "personal:user");
        let receipts:i64=db.query_row("SELECT count(*) FROM legacy_workspace_bindings WHERE chat_id='legacy-personal' AND workspace='organization:active'",[],|r|r.get(0)).unwrap();
        assert_eq!(receipts, 1);
    }
    #[test]
    fn existing_sessions_keep_workspace_and_legacy_sessions_stay_personal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugin-sessions.sqlite");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE bindings(chat_id TEXT PRIMARY KEY,subject TEXT NOT NULL); INSERT INTO bindings(chat_id,subject) VALUES ('legacy','user');").unwrap();
        drop(db);
        let db = open_bindings(dir.path()).unwrap();
        assert_eq!(bind(&db, "personal-chat", "user").unwrap(), "personal:user");
        // A chat bound to a selected workspace before plugins had owners.
        db.execute(
            "INSERT INTO bindings(chat_id,subject,tenant) VALUES('team-chat','user','organization:team')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO preferences VALUES (?1,?2)",
            params!["user", "organization:team"],
        )
        .unwrap();
        assert_eq!(bind(&db, "legacy", "user").unwrap(), "personal:user");
        assert_eq!(bind(&db, "team-chat", "user").unwrap(), "organization:team");
        assert_eq!(bind(&db, "personal-chat", "user").unwrap(), "personal:user");
        db.execute(
            "UPDATE preferences SET tenant='organization:other' WHERE subject='user'",
            [],
        )
        .unwrap();
        assert_eq!(bind(&db, "team-chat", "user").unwrap(), "organization:team");
        drop(db);
        let db = Connection::open(path).unwrap();
        assert_eq!(bind(&db, "team-chat", "user").unwrap(), "organization:team");
        // The plugin workspace selection no longer binds new chats.
        assert_eq!(bind(&db, "next-chat", "user").unwrap(), "personal:user");
        assert_eq!(
            bind(&db, "other-account", "other").unwrap(),
            "personal:other"
        );
        assert!(bind(&db, "team-chat", "other").is_err());
    }
    #[test]
    fn local_environment_keeps_an_allowlist_and_a_usable_path() {
        let environment = local_environment();
        assert!(environment.contains_key("PATH"));
        assert!(
            environment
                .keys()
                .all(|key| local::base_environment().contains_key(key))
        );
    }

    #[test]
    fn plugin_local_servers_shadow_workspace_plugins_with_the_same_name() {
        let hosted = Ok(serde_json::json!([
            {"address":"tools.linear.user.c1.list","plugin":"Linear","owner":"workspace"},
            {"address":"tools.notion.user.c2.find","plugin":"Notion","owner":"workspace"},
            {"address":"tools.linear.user.c3.list","plugin":"linear","owner":"personal"},
            {"connectionId":"c4","label":"Files ","owner":"workspace"},
        ]));
        let kept = without_shadowed(hosted, &["LINEAR".into(), "files".into()]).unwrap();
        let addresses: Vec<_> = kept
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["address"].as_str().unwrap_or_default().to_owned())
            .collect();
        assert_eq!(
            addresses,
            ["tools.notion.user.c2.find", "tools.linear.user.c3.list"]
        );
        let row = |label: &str, owner: &str| {
            zuse_protocol::plugins::PluginConnection::new(
                label.into(),
                "p".into(),
                label.into(),
                owner,
                zuse_protocol::plugins::PluginConnectionState::Connected,
                0.,
                true,
            )
        };
        let mut rows = vec![row("Linear", "organization"), row("Notion", "organization")];
        shadow_workspace_rows(&mut rows, &[row("linear", "user")]);
        assert!(rows[0].shadowed && !rows[1].shadowed);
    }
}
