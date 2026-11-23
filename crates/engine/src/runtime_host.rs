//! One device listener with independently retained workspace execution graphs.
use crate::{
    Engine, EngineConfig, EngineProfile, EngineRuntime, InstanceLock, account::Account, auth::Auth,
};
use async_trait::async_trait;
use futures::StreamExt;
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use zuse_protocol::methods;
use zuse_rpc::{RpcError, RpcReply, RpcService};
pub const CAPABILITY: &str = "workspace-runtime-host-v1";
struct Profile {
    runtime: Arc<EngineRuntime>,
    ipc: tokio::task::JoinHandle<()>,
    ipc_port: u16,
    actor_lifetime: CancellationToken,
    actor: Option<String>,
}
struct Foreground {
    key: String,
    generation: CancellationToken,
    actor: Option<String>,
    binding: String,
    selection: Option<(String, String)>,
}
struct CapturedUpload(Arc<dyn RpcService>);
#[async_trait]
impl RpcService for CapturedUpload {
    fn connection_lifetime(&self) -> Option<CancellationToken> {
        self.0.connection_lifetime()
    }
    async fn handle(
        &self,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if !matches!(method, methods::UPLOAD_CHUNK | methods::UPLOAD_COMMIT) {
            return Err(RpcError::Failed(
                "This captured connection only accepts attachment uploads.".into(),
            ));
        }
        if let Some(object) = params.as_object_mut() {
            object.remove("_zuseProfile");
        }
        self.0.handle(method, params).await
    }
}
struct BindingGrant {
    key: String,
    actor: Option<String>,
    lifetime: CancellationToken,
    created: std::time::Instant,
}
struct HostService(std::sync::Weak<NativeRuntimeHost>);
#[async_trait]
impl RpcService for HostService {
    async fn capture_connection(&self) -> Result<Option<Arc<dyn RpcService>>, RpcError> {
        self.0
            .upgrade()
            .ok_or(RpcError::Closed)?
            .capture_connection()
            .await
    }
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        self.0
            .upgrade()
            .ok_or(RpcError::Closed)?
            .handle(method, params)
            .await
    }
    async fn capture_operation(
        &self,
        binding: Option<String>,
    ) -> Result<Option<Arc<dyn RpcService>>, RpcError> {
        self.0
            .upgrade()
            .ok_or(RpcError::Closed)?
            .capture_operation(binding)
            .await
    }
}
struct ProfileRpc {
    service: Arc<dyn RpcService>,
    account: Account,
    actor: Option<String>,
    lifetime: CancellationToken,
}
impl ProfileRpc {
    fn current(&self) -> bool {
        !self.lifetime.is_cancelled()
            && self.account.status().user.map(|user| user.id) == self.actor
    }
}
#[async_trait]
impl RpcService for ProfileRpc {
    async fn capture_connection(&self) -> Result<Option<Arc<dyn RpcService>>, RpcError> {
        if !self.current() {
            return Err(RpcError::Closed);
        }
        Ok(None)
    }
    fn connection_lifetime(&self) -> Option<CancellationToken> {
        Some(self.lifetime.clone())
    }
    async fn capture_operation(
        &self,
        binding: Option<String>,
    ) -> Result<Option<Arc<dyn RpcService>>, RpcError> {
        if !self.current() {
            return Err(RpcError::Closed);
        }
        self.service.capture_operation(binding).await
    }
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        if !self.current() {
            return Err(RpcError::Failed(
                "This execution account ended. Reconnect from its original account.".into(),
            ));
        }
        let reply = self.service.handle(method, params).await?;
        if !self.current() {
            return Err(RpcError::Closed);
        }
        let lifetime = self.lifetime.clone();
        Ok(match reply {
            RpcReply::Stream(stream) => RpcReply::Stream(
                stream
                    .take_until(async move { lifetime.cancelled().await })
                    .boxed(),
            ),
            RpcReply::TypedStream(stream) => RpcReply::TypedStream(
                stream
                    .take_until(async move { lifetime.cancelled().await })
                    .boxed(),
            ),
            value => value,
        })
    }
}
pub struct NativeRuntimeHost {
    config: EngineConfig,
    auth: Auth,
    account: Account,
    lock: Arc<InstanceLock>,
    profiles: Mutex<BTreeMap<String, Profile>>,
    bindings: Mutex<BTreeMap<String, BindingGrant>>,
    foreground: Mutex<Foreground>,
    selection: Mutex<()>,
    weak: std::sync::OnceLock<std::sync::Weak<NativeRuntimeHost>>,
}
impl NativeRuntimeHost {
    pub async fn new(
        config: EngineConfig,
        auth: Auth,
        runtime: EngineRuntime,
    ) -> anyhow::Result<Arc<Self>> {
        let key = runtime
            .core
            .desktop_import_profile
            .to_string_lossy()
            .into_owned();
        let lock = runtime.core._instance_lock.clone();
        let account = runtime.core.account.unbound();
        let graph_selection =
            runtime
                .core
                .workspace_account_profile
                .as_ref()
                .and_then(|(_, org)| {
                    runtime
                        .core
                        .account
                        .selected_membership()
                        .map(|membership| (org.clone(), membership))
                });
        account.join_runtime_host();
        let profile = Self::serve_profile(runtime).await?;
        let host = Arc::new(Self {
            config,
            auth,
            account: account.clone(),
            lock,
            profiles: Mutex::new(BTreeMap::from([(key.clone(), profile)])),
            bindings: Mutex::new(BTreeMap::new()),
            foreground: Mutex::new(Foreground {
                key,
                generation: CancellationToken::new(),
                actor: account.status().user.map(|user| user.id),
                selection: graph_selection,
                binding: uuid::Uuid::new_v4().to_string(),
            }),
            selection: Mutex::new(()),
            weak: std::sync::OnceLock::new(),
        });
        let _ = host.weak.set(Arc::downgrade(&host));
        host.remember_binding().await;
        host.reconcile_actor()
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        host.install_quiescence().await;
        let weak = Arc::downgrade(&host);
        let mut changes = host.account.watch();
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                let Some(host) = weak.upgrade() else { return };
                if let Err(error) = host.reconcile_actor().await {
                    tracing::warn!(%error,"native workspace foreground could not refresh");
                }
            }
        });
        Ok(host)
    }
    async fn remember_binding(&self) {
        let foreground = self.foreground.lock().await;
        let mut bindings = self.bindings.lock().await;
        bindings.retain(|_, grant| {
            !grant.lifetime.is_cancelled()
                && grant.created.elapsed() < std::time::Duration::from_secs(15 * 60)
        });
        while bindings.len() >= 64 {
            let Some(oldest) = bindings
                .iter()
                .min_by_key(|(_, grant)| grant.created)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            bindings.remove(&oldest);
        }
        bindings.insert(
            foreground.binding.clone(),
            BindingGrant {
                key: foreground.key.clone(),
                actor: foreground.actor.clone(),
                lifetime: self.account.session_cancellation(),
                created: std::time::Instant::now(),
            },
        );
    }
    pub async fn listener_service(&self) -> Result<Arc<dyn RpcService>, RpcError> {
        self.capture_connection().await?.ok_or(RpcError::Closed)
    }
    pub async fn foreground_runtime(&self) -> Result<Arc<EngineRuntime>, RpcError> {
        self.reconcile_actor().await?;
        self.current().await.map(|(runtime, _)| runtime)
    }
    async fn install_quiescence(&self) {
        let Some(weak) = self.weak.get() else { return };
        let runtimes = self
            .profiles
            .lock()
            .await
            .values()
            .map(|profile| {
                (
                    profile.runtime.clone(),
                    profile.actor.clone(),
                    profile.actor_lifetime.clone(),
                )
            })
            .collect::<Vec<_>>();
        for (runtime, actor, lifetime) in runtimes {
            let public: Arc<dyn RpcService> = Arc::new(HostService(weak.clone()));
            runtime
                .core
                .browser_access
                .control()
                .set_public_service(public.clone());
            let gateway: Arc<dyn RpcService> = Arc::new(ProfileRpc {
                service: public.clone(),
                account: self.account.clone(),
                actor,
                lifetime,
            });
            runtime
                .core
                .browser_access
                .control()
                .set_gateway_service(gateway.clone());
            runtime
                .core
                .direct_access
                .control()
                .set_services(public.clone(), gateway.clone());
            runtime
                .core
                .relay_access
                .control()
                .set_services(public.clone(), gateway);
            runtime
                .core
                .managed_host
                .control()
                .restore_listener(&runtime.core.browser_access.control(), public.clone())
                .await;
            runtime
                .core
                .direct_access
                .control()
                .restore_on_startup(public.clone())
                .await;
            runtime
                .core
                .relay_access
                .control()
                .restore_on_startup(public)
                .await;
            let weak = weak.clone();
            *runtime
                .core
                .runtime_host_quiescent
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(move || {
                weak.upgrade().is_some_and(|host| {
                    host.profiles.try_lock().is_ok_and(|profiles| {
                        profiles.values().all(|profile| {
                            !profile.runtime.core.sessions.any_active()
                                && !profile.runtime.core.terminals.any_open()
                        })
                    })
                })
            }));
        }
    }
    async fn serve_profile(runtime: EngineRuntime) -> anyhow::Result<Profile> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let runtime = Arc::new(runtime);
        runtime.core.sessions.set_ipc_port(port);
        let actor_lifetime = runtime.core.account.session_cancellation();
        let actor = runtime
            .core
            .workspace_account_profile
            .as_ref()
            .map(|(user, _)| user.clone())
            .or_else(|| runtime.core.account.status().user.map(|user| user.id));
        let service: Arc<dyn RpcService> = Arc::new(ProfileRpc {
            service: runtime.core.rpc_service(),
            account: runtime.core.account.clone(),
            actor: actor.clone(),
            lifetime: actor_lifetime.clone(),
        });
        let ipc = tokio::spawn(zuse_rpc::serve_ws_listener(listener, service));
        Ok(Profile {
            runtime,
            ipc,
            ipc_port: port,
            actor_lifetime,
            actor,
        })
    }
    async fn current(&self) -> Result<(Arc<EngineRuntime>, CancellationToken), RpcError> {
        let foreground = self.foreground.lock().await;
        let profiles = self.profiles.lock().await;
        let profile = profiles.get(&foreground.key).ok_or(RpcError::Closed)?;
        Ok((profile.runtime.clone(), foreground.generation.clone()))
    }
    async fn discard_revoked_graph(&self, key: &str) {
        let profile = {
            let mut profiles = self.profiles.lock().await;
            if profiles
                .get(key)
                .is_some_and(|profile| profile.actor_lifetime.is_cancelled())
            {
                profiles.remove(key)
            } else {
                None
            }
        };
        if let Some(profile) = profile {
            profile.ipc.abort();
            profile.runtime.shutdown().await;
        }
    }
    async fn actor_current(&self, actor: &Option<String>) -> bool {
        let foreground = self.foreground.lock().await;
        foreground.actor == *actor
            && foreground.selection
                == self
                    .account
                    .selected_workspace()
                    .zip(self.account.selected_membership())
            && self
                .profiles
                .lock()
                .await
                .get(&foreground.key)
                .is_some_and(|profile| !profile.actor_lifetime.is_cancelled())
    }
    async fn select(
        &self,
        params: serde_json::Value,
        expected_binding: Option<String>,
    ) -> Result<RpcReply, RpcError> {
        let _selection = self.selection.lock().await;
        let current_binding = self.foreground.lock().await.binding.clone();
        if expected_binding
            .as_ref()
            .is_some_and(|binding| binding != &current_binding)
        {
            return Err(RpcError::Failed(
                "Workspace changed. Reopen this workspace before continuing.".into(),
            ));
        }
        let organization = params["orgId"]
            .as_str()
            .or_else(|| params["organizationId"].as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::BadParams("Choose a workspace.".into()))?;
        let (user, membership) = self
            .account
            .prepare_workspace_selection(organization)
            .await
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        let profile = EngineProfile::account_workspace(&self.config.data_dir, organization, &user)
            .with_membership_storage(&membership);
        let key = profile.store_root().to_string_lossy().into_owned();
        self.discard_revoked_graph(&key).await;
        if !self.profiles.lock().await.contains_key(&key) {
            let runtime = Engine::assemble_runtime_shared(
                &self.config,
                self.auth.clone(),
                profile,
                self.lock.clone(),
            )
            .await
            .map_err(|e| RpcError::Failed(format!("Could not open workspace: {e}")))?;
            let profile = Self::serve_profile(runtime)
                .await
                .map_err(|e| RpcError::Failed(format!("Could not serve workspace: {e}")))?;
            self.profiles.lock().await.insert(key.clone(), profile);
            self.install_quiescence().await;
        }
        let mut foreground = self.foreground.lock().await;
        self.account
            .publish_workspace_membership(&user, organization, &membership)
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        // The grace period starts when a foreground binding retires, rather
        // than when its workspace was originally opened.
        if let Some(grant) = self.bindings.lock().await.get_mut(&foreground.binding) {
            grant.created = std::time::Instant::now();
        }
        foreground.generation.cancel();
        *foreground = Foreground {
            key,
            generation: CancellationToken::new(),
            actor: Some(user),
            selection: Some((organization.to_owned(), membership.clone())),
            binding: uuid::Uuid::new_v4().to_string(),
        };
        let reply = serde_json::json!({"ok":true,"restartRequired":false,"profileChanged":true,"orgId":organization,"profileId":profile_id(&foreground.key),"profileBinding":foreground.binding});
        drop(foreground);
        self.remember_binding().await;
        RpcReply::value(&reply)
    }
    async fn reconcile_actor(&self) -> Result<(), RpcError> {
        let actor = self.account.status().user.map(|user| user.id);
        if self.actor_current(&actor).await {
            return Ok(());
        }
        let _selection = self.selection.lock().await;
        let actor = self.account.status().user.map(|user| user.id);
        let selection = self
            .account
            .selected_workspace()
            .zip(self.account.selected_membership());
        if self.actor_current(&actor).await {
            return Ok(());
        }
        let profile = Engine::resolve_profile(
            &self.config,
            &self.auth,
            Engine::initial_workspace_scope(&self.auth),
        )
        .map_err(|e| RpcError::Failed(e.to_string()))?
        .ok_or_else(|| RpcError::Failed("Select a workspace to continue.".into()))?;
        let key = profile.store_root().to_string_lossy().into_owned();
        self.discard_revoked_graph(&key).await;
        if !self.profiles.lock().await.contains_key(&key) {
            let runtime = Engine::assemble_runtime_shared(
                &self.config,
                self.auth.clone(),
                profile,
                self.lock.clone(),
            )
            .await
            .map_err(|e| RpcError::Failed(e.to_string()))?;
            let profile = Self::serve_profile(runtime)
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?;
            self.profiles.lock().await.insert(key.clone(), profile);
            self.install_quiescence().await;
        }
        let mut foreground = self.foreground.lock().await;
        if self.account.status().user.map(|user| user.id) != actor
            || self
                .account
                .selected_workspace()
                .zip(self.account.selected_membership())
                != selection
        {
            return Err(RpcError::Closed);
        }
        // The grace period starts when a foreground binding retires, rather
        // than when its workspace was originally opened.
        if let Some(grant) = self.bindings.lock().await.get_mut(&foreground.binding) {
            grant.created = std::time::Instant::now();
        }
        foreground.generation.cancel();
        *foreground = Foreground {
            key,
            generation: CancellationToken::new(),
            actor,
            selection,
            binding: uuid::Uuid::new_v4().to_string(),
        };
        drop(foreground);
        self.remember_binding().await;
        Ok(())
    }
    pub fn active_turn_count_now(&self) -> usize {
        self.profiles
            .try_lock()
            .map(|profiles| {
                profiles
                    .values()
                    .map(|p| p.runtime.core.sessions.active_turn_count())
                    .sum()
            })
            .unwrap_or(1)
    }
    pub fn checkpoint_for_update(&self) -> Result<(), String> {
        let profiles = self
            .profiles
            .try_lock()
            .map_err(|_| "Workspace host is busy. Try again.".to_owned())?;
        for profile in profiles.values() {
            if let Err(error) = profile.runtime.core.sessions.checkpoint_for_update() {
                for profile in profiles.values() {
                    profile.runtime.core.sessions.cancel_update_restart();
                }
                return Err(error.to_string());
            }
        }
        Ok(())
    }
    pub fn cancel_update_restart(&self) {
        if let Ok(profiles) = self.profiles.try_lock() {
            for profile in profiles.values() {
                profile.runtime.core.sessions.cancel_update_restart();
            }
        }
    }
    pub async fn shutdown(&self) {
        let _selection = self.selection.lock().await;
        self.foreground.lock().await.generation.cancel();
        self.account.retire_actor();
        let profiles = std::mem::take(&mut *self.profiles.lock().await);
        for (_, profile) in profiles {
            profile.ipc.abort();
            profile.runtime.shutdown().await;
        }
    }
    pub async fn active_turn_count(&self) -> usize {
        self.profiles
            .lock()
            .await
            .values()
            .map(|p| p.runtime.core.sessions.active_turn_count())
            .sum()
    }
}
#[async_trait]
impl RpcService for NativeRuntimeHost {
    async fn capture_connection(&self) -> Result<Option<Arc<dyn RpcService>>, RpcError> {
        self.reconcile_actor().await?;
        let weak = self.weak.get().ok_or(RpcError::Closed)?.clone();
        Ok(Some(Arc::new(ProfileRpc {
            service: Arc::new(HostService(weak)),
            account: self.account.clone(),
            actor: self.account.status().user.map(|user| user.id),
            lifetime: self.account.session_cancellation(),
        })))
    }
    async fn capture_operation(
        &self,
        binding: Option<String>,
    ) -> Result<Option<Arc<dyn RpcService>>, RpcError> {
        self.reconcile_actor().await?;
        // Current workspace uploads never expire merely because the app has
        // remained open; only retired bindings have a bounded grace period.
        self.remember_binding().await;
        let binding = binding
            .ok_or_else(|| RpcError::Failed("Choose a workspace before uploading.".into()))?;
        let actor = self.account.status().user.map(|user| user.id);
        let bindings = self.bindings.lock().await;
        let grant = bindings
            .get(&binding)
            .filter(|grant| {
                grant.actor == actor
                    && !grant.lifetime.is_cancelled()
                    && grant.created.elapsed() < std::time::Duration::from_secs(15 * 60)
            })
            .ok_or_else(|| {
                RpcError::Failed("Workspace capture expired. Choose the file again.".into())
            })?;
        let profiles = self.profiles.lock().await;
        let profile = profiles.get(&grant.key).ok_or(RpcError::Closed)?;
        let captured: Arc<dyn RpcService> = Arc::new(ProfileRpc {
            service: profile.runtime.core.rpc_service(),
            account: self.account.clone(),
            actor: grant.actor.clone(),
            lifetime: grant.lifetime.clone(),
        });
        Ok(Some(Arc::new(CapturedUpload(captured))))
    }
    async fn handle(
        &self,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        self.reconcile_actor().await?;
        let supplied = params
            .as_object_mut()
            .and_then(|object| object.remove("_zuseProfile"))
            .and_then(|value| value.as_str().map(str::to_owned));
        if matches!(method, methods::UPLOAD_CHUNK | methods::UPLOAD_COMMIT) {
            let service = self
                .capture_operation(supplied.clone())
                .await?
                .ok_or(RpcError::Closed)?;
            return service.handle(method, params).await;
        }
        let control = unbound_control(method);
        let foreground = self.foreground.lock().await;
        if foreground.actor != self.account.status().user.map(|user| user.id) {
            return Err(RpcError::Closed);
        }
        let actor_epoch = self.account.session_cancellation();
        if supplied
            .as_ref()
            .is_some_and(|binding| binding != &foreground.binding)
            || (!control && supplied.is_none())
        {
            return Err(RpcError::Failed(
                "Workspace changed. Reopen this workspace before continuing.".into(),
            ));
        }
        let profile_id = profile_id(&foreground.key);
        let binding = foreground.binding.clone();
        let generation = foreground.generation.clone();
        let runtime = self
            .profiles
            .lock()
            .await
            .get(&foreground.key)
            .ok_or(RpcError::Closed)?
            .runtime
            .clone();
        drop(foreground);
        if method == methods::SELECT_ORG {
            return self.select(params, supplied).await;
        }
        if matches!(method, methods::ENGINE_INFO | methods::LOCAL_DEVICE) {
            let mut info = Engine::engine_info(&self.config, runtime.workspace_scope())
                .map_err(|e| RpcError::Failed(e.to_string()))?;
            info.capabilities.push(CAPABILITY.into());
            info.capabilities
                .push(format!("workspace-runtime-binding:{binding}"));
            info.profile_id = Some(profile_id);
            return RpcReply::value(&info);
        }
        if method == methods::ENGINE_READY {
            return RpcReply::value(&serde_json::json!({"ready":true}));
        }
        let result = runtime.core.rpc_service().handle(method, params).await?;
        // Identity watches must deliver the new selection to other viewports;
        // their consumers then retire foreground state and acquire a new binding.
        if matches!(method, methods::CLOUD_ACCOUNT_STATUS | methods::AUTH_STATUS) {
            return Ok(result);
        }
        if generation.is_cancelled() || actor_epoch.is_cancelled() {
            return Err(RpcError::Closed);
        }
        Ok(match result {
            RpcReply::Stream(stream) => RpcReply::Stream(
                stream
                    .take_until(async move { generation.cancelled().await })
                    .boxed(),
            ),
            RpcReply::TypedStream(stream) => RpcReply::TypedStream(
                stream
                    .take_until(async move { generation.cancelled().await })
                    .boxed(),
            ),
            value => value,
        })
    }
}

// Account and billing recovery remain available without an opened profile.
// Hosted runtime gateways, uploads and task content are deliberately excluded.
fn unbound_control(method: &str) -> bool {
    matches!(
        method,
        methods::WATCH_WORKSPACE_CONTENT_ACCESS
            | methods::ENGINE_INFO
            | methods::LOCAL_DEVICE
            | methods::ENGINE_READY
            | methods::AUTH_STATUS
            | methods::SIGN_IN
            | methods::SIGN_IN_HEADLESS
            | methods::COMPLETE_SIGN_IN
            | methods::SIGN_OUT
            | methods::LIST_ORGS
            | methods::CREATE_ORG
            | methods::SELECT_ORG
            | methods::CLOUD_ACCOUNT_STATUS
            | methods::CLOUD_ACCOUNT_SIGN_IN
            | methods::CLOUD_ACCOUNT_SIGN_OUT
            | methods::CLOUD_WORKSPACE_LIST
            | methods::CLOUD_WORKSPACE_CREATE
            | methods::CLOUD_WORKSPACE_DEFAULT
            | methods::CLOUD_WORKSPACE_TEAM
            | methods::CLOUD_MODEL_POLICY
            | methods::CLOUD_MODEL_POLICY_UPDATE
            | methods::CLOUD_MODEL_PREFERENCES
            | methods::CLOUD_MODEL_PREFERENCES_UPDATE
            | methods::CLOUD_WORKSPACE_NAME_UPDATE
            | methods::CLOUD_WORKSPACE_DEFAULTS_UPDATE
            | methods::CLOUD_WORKSPACE_DELETION
            | methods::CLOUD_WORKSPACE_DELETION_REQUEST
            | methods::CLOUD_WORKSPACE_AUTOMATIONS
            | methods::CLOUD_WORKSPACE_AUTOMATION_SAVE
            | methods::CLOUD_WORKSPACE_AUTOMATION_TRIGGER
            | methods::CLOUD_WORKSPACE_AUTOMATION_RUNS
            | methods::CLOUD_WORKSPACE_AGREEMENT
            | methods::CLOUD_WORKSPACE_MEMBER_UPDATE
            | methods::CLOUD_WORKSPACE_INVITE
            | methods::CLOUD_WORKSPACE_INVITE_REVOKE
            | methods::CLOUD_WORKSPACE_CLEANUP
            | methods::CLOUD_BILLING_SUMMARY
            | methods::CLOUD_BILLING_USAGE
            | methods::CLOUD_BILLING_CAP
            | methods::CLOUD_BILLING_MEMBER_LIMITS
            | methods::CLOUD_BILLING_MEMBER_LIMITS_UPDATE
            | methods::CLOUD_PREPAID_BALANCE
            | methods::CLOUD_PREPAID_CHECKOUT
            | methods::CLOUD_BILLING_ENTITLEMENTS
            | methods::CLOUD_BILLING_CHECKOUT
            | methods::CLOUD_BILLING_PORTAL
            | methods::LIST_AGENT_ACCOUNTS
            | methods::ACTIVATE_AGENT_ACCOUNT
            | methods::FORGET_AGENT_ACCOUNT
            | methods::START_AGENT_LOGIN
            | methods::COMPLETE_AGENT_LOGIN
            | methods::POLL_AGENT_LOGIN
            | methods::CANCEL_AGENT_LOGIN
            | methods::MODEL_CONNECTIONS
            | methods::MODEL_CONNECT
            | methods::MODEL_RENAME
            | methods::MODEL_PREFERRED
            | methods::MODEL_DISCONNECT
            | methods::MODEL_ACKNOWLEDGE_PLAN
            | methods::MODEL_CANCEL_LOGIN
            | methods::MODEL_COMPLETE_LOGIN
    )
}

fn profile_id(key: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(key.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EngineCore, registry::HarnessRegistry};
    use zuse_protocol::{AgentEvent, HarnessId, RunRequest};
    use zuse_providers::{Harness, HarnessError, RunControls};
    struct Echo;
    #[async_trait]
    impl RpcService for Echo {
        async fn handle(&self, method: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
            if method == methods::WATCH_CHATS {
                return Ok(RpcReply::Stream(
                    futures::stream::once(async { serde_json::json!({"owner":"alice"}) })
                        .chain(futures::stream::pending())
                        .boxed(),
                ));
            }
            RpcReply::value(&serde_json::json!({"owner":"alice"}))
        }
    }
    #[tokio::test]
    async fn original_private_ipc_cannot_control_a_replacement_actor() {
        let root = tempfile::tempdir().unwrap();
        let account = Account::fixture_signed_in(root.path(), "http://127.0.0.1:1".into(), "alice");
        let service = ProfileRpc {
            service: Arc::new(Echo),
            actor: Some("alice".into()),
            lifetime: account.session_cancellation(),
            account: account.clone(),
        };
        service
            .handle(methods::LIST_AGENT_ACCOUNTS, serde_json::json!({}))
            .await
            .unwrap();
        let mut stream = match service
            .handle(methods::WATCH_CHATS, serde_json::json!({}))
            .await
            .unwrap()
        {
            RpcReply::Stream(stream) => stream,
            _ => panic!("stream"),
        };
        assert!(stream.next().await.is_some());
        account.fixture_install("bob");
        assert!(
            service
                .handle(methods::LIST_AGENT_ACCOUNTS, serde_json::json!({}))
                .await
                .is_err()
        );
        assert!(
            service
                .handle(methods::CLOUD_ACCOUNT_SIGN_OUT, serde_json::json!({}))
                .await
                .is_err()
        );
        assert!(stream.next().await.is_none());
    }
    #[tokio::test]
    async fn background_default_selection_opens_owned_foreground_without_stopping_local_profile() {
        let root = tempfile::tempdir().unwrap();
        let account = Account::shared(root.path()).unwrap();
        account.fixture_install("alice");
        account.fixture_skip_workspace_bootstrap();
        let config = EngineConfig {
            data_dir: root.path().into(),
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            ipc_port: 0,
            default_harness: HarnessId::Mock,
            org_id: None,
            workos_client_id: Some(String::new()),
        };
        let auth = Engine::build_auth(&config).await;
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(root.path()).unwrap(),
            Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let runtime = EngineRuntime {
            core,
            host_relay: std::sync::Mutex::new(None),
        };
        let host = NativeRuntimeHost::new(config, auth, runtime).await.unwrap();
        let old_key = host.foreground.lock().await.key.clone();
        let actor_lifetime = account.session_cancellation();
        account
            .publish_workspace_membership(
                "alice",
                "org-native-default",
                "membership-native-default",
            )
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if host.foreground.lock().await.selection.as_ref()
                    == Some(&(
                        "org-native-default".into(),
                        "membership-native-default".into(),
                    ))
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let (current, _) = host.current().await.unwrap();
        current
            .core
            .workspace
            .create_chat(
                "first-owned-chat",
                None,
                Some(&current.core.device_id),
                None,
                None,
            )
            .unwrap();
        let ownership = current
            .core
            .workspace
            .chat_ownership("first-owned-chat")
            .unwrap()
            .unwrap();
        assert_eq!(ownership.workspace_id, "org-native-default");
        assert_eq!(ownership.creator_user_id, "alice");
        assert_eq!(ownership.creator_membership_id, "membership-native-default");
        assert!(host.profiles.lock().await.contains_key(&old_key));
        assert!(!actor_lifetime.is_cancelled());
        host.shutdown().await;
    }
    struct Feed {
        receiver: std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<AgentEvent>>>,
        interrupt: Arc<std::sync::Mutex<Option<CancellationToken>>>,
    }
    #[async_trait]
    impl Harness for Feed {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Retained fixture"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> zuse_protocol::SteeringMode {
            zuse_protocol::SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[zuse_protocol::ReasoningLevel] {
            &[]
        }
        async fn models(&self) -> Result<Vec<zuse_protocol::Model>, HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            _: RunRequest,
            controls: RunControls,
        ) -> Result<
            futures::stream::BoxStream<'static, Result<AgentEvent, HarnessError>>,
            HarnessError,
        > {
            *self.interrupt.lock().unwrap() = Some(controls.interrupt);
            let mut receiver = self.receiver.lock().unwrap().take().unwrap();
            Ok(futures::stream::poll_fn(move |cx| {
                receiver.poll_recv(cx).map(|event| event.map(Ok))
            })
            .boxed())
        }
    }
    #[tokio::test]
    async fn foreground_change_retains_execution_and_private_ipc_and_rejects_stale_content() {
        let root = tempfile::tempdir().unwrap();
        let config = EngineConfig {
            data_dir: root.path().into(),
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            ipc_port: 0,
            default_harness: HarnessId::Mock,
            org_id: None,
            workos_client_id: Some(String::new()),
        };
        let auth = Engine::build_auth(&config).await;
        let registry = Arc::new(HarnessRegistry::new());
        let (feed, receiver) = tokio::sync::mpsc::unbounded_channel();
        let interrupt = Arc::new(std::sync::Mutex::new(None));
        registry.register(Arc::new(Feed {
            receiver: std::sync::Mutex::new(Some(receiver)),
            interrupt: interrupt.clone(),
        }));
        let core = EngineCore::assemble_with_profile(
            EngineProfile::development(root.path(), "org-a", "alice"),
            registry,
            HarnessId::Mock,
            None,
        )
        .unwrap();
        core.workspace
            .create_chat(
                "overlap",
                None,
                Some(&core.device_id),
                None,
                Some("/original-a".into()),
            )
            .unwrap();
        let runtime = EngineRuntime {
            core,
            host_relay: std::sync::Mutex::new(None),
        };
        let host = NativeRuntimeHost::new(config, auth, runtime).await.unwrap();
        let (a, _) = host.current().await.unwrap();
        let a_binding = host.foreground.lock().await.binding.clone();
        let a_key = host.foreground.lock().await.key.clone();
        host.bindings
            .lock()
            .await
            .get_mut(&a_binding)
            .unwrap()
            .created = std::time::Instant::now() - std::time::Duration::from_secs(16 * 60);
        assert!(
            host.capture_operation(Some(a_binding.clone()))
                .await
                .is_ok(),
            "an active workspace upload binding remains valid after fifteen minutes"
        );
        let a_port = host.profiles.lock().await.get(&a_key).unwrap().ipc_port;
        let mut old_watch = match host
            .handle(
                methods::WATCH_CHATS,
                serde_json::json!({"_zuseProfile":a_binding}),
            )
            .await
            .unwrap()
        {
            RpcReply::Stream(stream) => stream,
            _ => panic!("chat stream"),
        };
        assert!(old_watch.next().await.is_some());
        let request=serde_json::from_value(serde_json::json!({"prompt":"Keep working in A","cwd":root.path(),"sandbox":"workspace-write"})).unwrap();
        a.core
            .sessions
            .dispatch("overlap", HarnessId::Mock, request, None)
            .await
            .unwrap();
        for _ in 0..50 {
            if interrupt.lock().unwrap().is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let run_lifetime = interrupt.lock().unwrap().clone().expect("harness started");
        let core_b = EngineCore::assemble_with_profile_shared(
            EngineProfile::development(root.path(), "org-b", "alice"),
            Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
            host.lock.clone(),
        )
        .unwrap();
        core_b
            .workspace
            .create_chat(
                "overlap",
                None,
                Some(&core_b.device_id),
                None,
                Some("/separate-b".into()),
            )
            .unwrap();
        let b_key = core_b.desktop_import_profile.to_string_lossy().into_owned();
        let b = serve_profile_for_test(core_b).await;
        host.profiles.lock().await.insert(b_key.clone(), b);
        let b_binding = uuid::Uuid::new_v4().to_string();
        {
            let mut foreground = host.foreground.lock().await;
            foreground.generation.cancel();
            *foreground = Foreground {
                key: b_key,
                generation: CancellationToken::new(),
                actor: None,
                selection: None,
                binding: b_binding.clone(),
            };
        }
        assert!(
            old_watch.next().await.is_none(),
            "old foreground stream retires"
        );
        assert!(
            !run_lifetime.is_cancelled(),
            "foreground change does not stop original execution"
        );
        assert!(
            host.handle(
                methods::WATCH_CHATS,
                serde_json::json!({"_zuseProfile":a_binding})
            )
            .await
            .is_err()
        );
        assert!(
            host.handle(methods::WATCH_CHATS, serde_json::json!({}))
                .await
                .is_err()
        );
        assert!(
            host.handle(
                methods::SELECT_ORG,
                serde_json::json!({"orgId":"org-a","_zuseProfile":a_binding})
            )
            .await
            .is_err(),
            "stale control mutation cannot change selection"
        );
        let (b, _) = host.current().await.unwrap();
        assert_eq!(
            b.core
                .workspace
                .chat("overlap")
                .unwrap()
                .unwrap()
                .cwd
                .as_deref(),
            Some("/separate-b")
        );
        assert_eq!(
            a.core
                .workspace
                .chat("overlap")
                .unwrap()
                .unwrap()
                .cwd
                .as_deref(),
            Some("/original-a")
        );
        assert!(
            host.profiles.lock().await.contains_key(&a_key),
            "original graph stays retained"
        );
        let private_a = zuse_rpc::connect_ws(&format!("ws://127.0.0.1:{a_port}"))
            .await
            .unwrap();
        let original_identity = private_a
            .call(methods::LOCAL_DEVICE, serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(
            original_identity["profileId"],
            profile_id(&a_key),
            "original agent IPC is still routed to A"
        );
        let mut private_chats = private_a
            .subscribe_scoped(methods::WATCH_CHATS, serde_json::json!({}))
            .await
            .unwrap();
        let retained_rows = private_chats.recv().await.unwrap();
        assert_eq!(retained_rows[0]["cwd"], "/original-a");
        drop(private_chats);
        let upload = zuse_rpc::memory_client(host.clone());
        let captured = upload
            .call(
                "zuse.captureOperation",
                serde_json::json!({"profileBinding":a_binding}),
            )
            .await
            .unwrap();
        assert_eq!(captured["captured"], true);
        assert!(
            upload
                .call(methods::WATCH_CHATS, serde_json::json!({}))
                .await
                .is_err(),
            "upload capture cannot become old-profile content access"
        );
        upload
            .call(
                methods::UPLOAD_CHUNK,
                serde_json::json!({"uploadId":"captured-a","seq":0,"data":"YQ=="}),
            )
            .await
            .unwrap();
        let committed = upload
            .call(
                methods::UPLOAD_COMMIT,
                serde_json::json!({"uploadId":"captured-a","fileName":"original.txt"}),
            )
            .await
            .unwrap();
        let path = std::path::Path::new(committed["path"].as_str().unwrap());
        assert!(path.starts_with(a.core.uploads.dir()));
        assert!(!path.starts_with(b.core.uploads.dir()));
        assert_eq!(std::fs::read(path).unwrap(), b"a");
        feed.send(AgentEvent::Done {
            status: zuse_protocol::DoneStatus::Completed,
            result: None,
            error: None,
            session_id: None,
        })
        .unwrap();
        drop(feed);
        host.shutdown().await;
    }
    async fn serve_profile_for_test(core: EngineCore) -> Profile {
        NativeRuntimeHost::serve_profile(EngineRuntime {
            core,
            host_relay: std::sync::Mutex::new(None),
        })
        .await
        .unwrap()
    }
}
