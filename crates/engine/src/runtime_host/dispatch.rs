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
            // Clients that predate bindings upload into the open workspace.
            let binding = match supplied {
                Some(binding) => binding,
                None => self.foreground.lock().await.binding.clone(),
            };
            let service = self
                .capture_operation(Some(binding))
                .await?
                .ok_or(RpcError::Closed)?;
            return service.handle(method, params).await;
        }
        let foreground = self.foreground.lock().await;
        if foreground.actor != self.account.status().user.map(|user| user.id) {
            return Err(RpcError::Closed);
        }
        let actor_epoch = self.account.session_cancellation();
        // A stale binding is refused so a viewer can't act in a workspace it
        // didn't open. A request with no binding at all comes from a client
        // that predates bindings (iPhone and Android builds before team
        // workspaces); it means "the open workspace", as it always did.
        if supplied
            .as_ref()
            .is_some_and(|binding| binding != &foreground.binding)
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
