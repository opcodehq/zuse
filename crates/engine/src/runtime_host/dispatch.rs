use super::*;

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
        // Authorized by the control token of the open workspace's Zapper
        // store: a token from another workspace is refused there.
        zuse_protocol::control::CALL
            | methods::WATCH_WORKSPACE_CONTENT_ACCESS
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
            | methods::CLOUD_WORKSPACE_INVITATIONS_RECEIVED
            | methods::CLOUD_WORKSPACE_INVITATION_ACCEPT
            | methods::CLOUD_WORKSPACE_INVITATION_DECLINE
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
            | methods::CLOUD_WORKSPACE_INVITE_RESEND
            | methods::CLOUD_WORKSPACE_INVITE_REVOKE
            | methods::CLOUD_WORKSPACE_CLEANUP
            | methods::CLOUD_BILLING_SUMMARY
            | methods::CLOUD_BILLING_USAGE
            | methods::CLOUD_BILLING_CAP
            | methods::CLOUD_PHONE_SETTINGS
            | methods::CLOUD_PHONE_SETTINGS_UPDATE
            | methods::CLOUD_PHONE_KEY_CONNECT
            | methods::CLOUD_PHONE_KEY_DISCONNECT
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
