use super::*;

impl Transport {
    pub(super) async fn sync(&self) -> Result<Vec<Connection>, Error> {
        let rows = self.accounts.list().await?;
        let current = rows
            .iter()
            .map(|r| (r.id.clone(), (r.authorization_generation, r.authorized)))
            .collect::<HashMap<_, _>>();
        let changed = {
            let mut versions = lock(&self.versions);
            let changed = versions
                .iter()
                .filter_map(|(id, prior)| (current.get(id) != Some(prior)).then_some(id.clone()))
                .collect::<Vec<_>>();
            *versions = current;
            changed
        };
        for id in changed {
            lock(&self.caches).remove(&id);
            if let Some(broker) = self.broker.get().and_then(Weak::upgrade) {
                broker.forget(&id);
            }
        }
        *lock(&self.names) = rows
            .iter()
            .map(|r| {
                (
                    r.id.clone(),
                    if r.name.contains('@') {
                        match r.provider {
                            Provider::Chatgpt => "ChatGPT".into(),
                            Provider::Supergrok => "SuperGrok".into(),
                        }
                    } else {
                        r.name.clone()
                    },
                )
            })
            .collect();
        Ok(rows)
    }
    pub(super) fn slot(&self, id: &str) -> Result<Arc<AsyncMutex<Cached>>, Error> {
        let mut caches = lock(&self.caches);
        if let Some(slot) = caches.get_mut(id) {
            slot.used = Instant::now();
            return Ok(slot.value.clone());
        }
        if caches.len() >= 128 {
            let oldest = caches
                .iter()
                .filter(|(_, slot)| Arc::strong_count(&slot.value) == 1)
                .min_by_key(|(_, slot)| slot.used)
                .map(|(id, _)| id.clone())
                .ok_or_else(|| failure("model_inventory_busy", None))?;
            caches.remove(&oldest);
        }
        let value = Arc::new(AsyncMutex::new(Cached::default()));
        caches.insert(
            id.into(),
            CacheSlot {
                value: value.clone(),
                used: Instant::now(),
            },
        );
        Ok(value)
    }
    pub(super) async fn models(&self, connection: &Connection) -> Result<Vec<HarnessModel>, Error> {
        let slot = self.slot(&connection.id)?;
        let mut cache = slot.lock().await;
        if cache
            .loaded
            .is_some_and(|at| at.elapsed() < Duration::from_secs(15 * 60))
        {
            if let Some(models) = &cache.value {
                return Ok(models.clone());
            }
        }
        if cache.error_until.is_some_and(|at| at > Instant::now()) {
            return Err(failure("model_inventory_unavailable", None));
        }
        let lifetime = self.accounts.lifetime(&connection.id);
        let load = async {
            let credential = self.accounts.credential(&connection.id).await?;
            if credential.provider != connection.provider {
                return Err(failure("model_provider_mismatch", None));
            }
            let response = self
                .http
                .get(&self.endpoints[usize::from(connection.provider == Provider::Supergrok)])
                .bearer_auth(credential.access_token)
                .send()
                .await
                .map_err(|_| failure("model_inventory_unavailable", None))?;
            if !response.status().is_success() {
                return Err(failure(
                    "model_inventory_unavailable",
                    Some(response.status().as_u16()),
                ));
            }
            if response
                .content_length()
                .is_some_and(|n| n > INVENTORY_LIMIT as u64)
            {
                return Err(failure("invalid_model_inventory", None));
            }
            let mut bytes = Vec::new();
            let mut stream = response.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| failure("model_inventory_unavailable", None))?;
                if bytes.len() + chunk.len() > INVENTORY_LIMIT {
                    return Err(failure("invalid_model_inventory", None));
                }
                bytes.extend_from_slice(&chunk);
            }
            inventory(
                connection.provider,
                serde_json::from_slice(&bytes)
                    .map_err(|_| failure("invalid_model_inventory", None))?,
            )
        };
        let result = tokio::select! {biased;_=lifetime.cancelled()=>Err(Error::Interrupted),result=load=>result};
        match result {
            Ok(models) => {
                cache.loaded = Some(Instant::now());
                cache.error_until = None;
                cache.value = Some(models.clone());
                Ok(models)
            }
            Err(error) => {
                cache.error_until = Some(Instant::now() + Duration::from_secs(15));
                Err(error)
            }
        }
    }
}
impl Transport {
    pub(super) async fn require_model_policy(&self, model: &str) -> Result<(), Error> {
        if let Some(workspace) = self.workspace.get() {
            let policy = workspace.policy().await?;
            if !crate::workspace_models::WorkspaceModels::policy_allows(
                &policy,
                model,
                model.starts_with("api/") && !self.api.is_subscription(model),
            ) {
                return Err(Error::paused(
                    "This model connection is restricted by the workspace policy.",
                ));
            }
        }
        Ok(())
    }
    pub(super) async fn request_bound(
        &self,
        connection_id: &str,
        mut input: ModelInput,
    ) -> Result<ModelOutput, Error> {
        if input.model.starts_with("managed/") {
            return self
                .managed
                .get()
                .ok_or(Error::AccountsUnavailable)?
                .request(connection_id, input, self.wire.as_ref())
                .await;
        }
        if input.model.starts_with("workspace/") {
            let workspace = self.workspace.get().ok_or(Error::AccountsUnavailable)?;
            let (model, credential) = workspace.credential(&input.model, &input.root_id).await?;
            if credential.connection_id != connection_id {
                return Err(Error::paused(
                    "The selected model connection changed. Retry with the current connection.",
                ));
            }
            input.model = model;
            let lifetime = self.accounts.lifetime(connection_id);
            let request = self.wire.request(
                input,
                AccountCredential {
                    connection_id: credential.connection_id,
                    provider: "workspace".into(),
                    access_token: credential.access_token,
                    authorization_generation: credential.authorization_generation,
                    route: Some(credential.route),
                },
            );
            return tokio::select! {biased; _=lifetime.cancelled()=>Err(Error::Interrupted),result=request=>result};
        }
        if input.model.starts_with("cloud/") {
            let hosted = self.hosted.get().ok_or(Error::AccountsUnavailable)?;
            let (model, credential) = hosted.credential(&input.model).await?;
            if credential.connection_id != connection_id {
                return Err(Error::AccountsUnavailable);
            }
            input.model = model;
            return self
                .wire
                .request(
                    input,
                    AccountCredential {
                        connection_id: credential.connection_id,
                        provider: "cloud".into(),
                        access_token: credential.access_token,
                        authorization_generation: credential.authorization_generation,
                        route: Some(credential.route),
                    },
                )
                .await;
        }
        if input.model.starts_with("local/") {
            let local = self.local.get().ok_or(Error::AccountsUnavailable)?;
            let (model, credential) = local.credential(&input.model).await?;
            if credential.connection_id != connection_id {
                return Err(Error::paused(
                    "Local login changed. Retry with the selected account.",
                ));
            }
            input.model = model;
            let lifetime = self.accounts.lifetime(connection_id);
            let request = self.wire.request(
                input,
                AccountCredential {
                    connection_id: credential.connection_id,
                    provider: "local".into(),
                    access_token: credential.access_token,
                    authorization_generation: credential.authorization_generation,
                    route: Some(credential.route),
                },
            );
            return tokio::select! { biased; _=lifetime.cancelled()=>Err(Error::Interrupted), result=request=>result };
        }
        if input.model.starts_with("api/") {
            let (model, credential) = self.api.credential(&input.model)?;
            if credential.connection_id != connection_id {
                return Err(Error::AccountsUnavailable);
            }
            input.model = model;
            let lifetime = self.accounts.lifetime(connection_id);
            let request = self.wire.request(
                input,
                AccountCredential {
                    connection_id: credential.connection_id,
                    provider: "api".into(),
                    access_token: credential.access_token,
                    route: Some(credential.route),
                    authorization_generation: credential.authorization_generation,
                },
            );
            return tokio::select! { biased; _=lifetime.cancelled()=>Err(Error::Interrupted), result=request=>result };
        }
        let (provider, model) = parse_model(&input.model)?;
        let model = model.to_owned();
        let lifetime = self.accounts.lifetime(connection_id);
        let credential = tokio::select! {biased;_=lifetime.cancelled()=>return Err(Error::Interrupted),credential=self.accounts.credential(connection_id)=>credential?};
        if credential.provider != provider {
            return Err(failure("model_provider_mismatch", None));
        }
        if input.cancel.is_cancelled() || self.stop.is_cancelled() {
            return Err(Error::Interrupted);
        }
        input.model = model;
        let authorization_generation = lock(&self.versions)
            .get(connection_id)
            .map_or(0, |(generation, _)| *generation);
        tokio::select! {biased;_=lifetime.cancelled()=>Err(Error::Interrupted),result=self.wire
        .request(
            input,
            AccountCredential {
                connection_id: credential.connection_id,
                provider: provider.as_str().into(),
                access_token: credential.access_token,
                route: None,
                authorization_generation,
            },
        )=>result}
    }
}
#[async_trait]
impl BrokerHost for Transport {
    async fn connections(&self, input: &ModelInput) -> Result<Vec<BrokerConnection>, Error> {
        self.require_model_policy(&input.model).await?;
        if input.model.starts_with("managed/") {
            let managed = self.managed.get().ok_or(Error::AccountsUnavailable)?;
            let (_, credential) = managed.credential(&input.model).await?;
            return Ok(vec![BrokerConnection {
                id: credential.connection_id,
                authorized: true,
                preferred: true,
            }]);
        }
        if input.model.starts_with("workspace/") {
            let workspace = self.workspace.get().ok_or(Error::AccountsUnavailable)?;
            let (_, credential) = workspace.credential(&input.model, &input.root_id).await?;
            return Ok(vec![BrokerConnection {
                id: credential.connection_id,
                authorized: true,
                preferred: true,
            }]);
        }
        if input.model.starts_with("cloud/") {
            let hosted = self.hosted.get().ok_or(Error::AccountsUnavailable)?;
            let (_, credential) = hosted.credential(&input.model).await?;
            return Ok(vec![BrokerConnection {
                id: credential.connection_id,
                authorized: true,
                preferred: true,
            }]);
        }
        if input.model.starts_with("local/") {
            let local = self.local.get().ok_or(Error::AccountsUnavailable)?;
            let (_, credential) = local.credential(&input.model).await?;
            return Ok(vec![BrokerConnection {
                id: credential.connection_id,
                authorized: true,
                preferred: true,
            }]);
        }
        if input.model.starts_with("api/") {
            let id = self.api.connection(&input.model)?;
            return Ok(vec![BrokerConnection {
                id,
                authorized: true,
                preferred: true,
            }]);
        }
        let (provider, _) = parse_model(&input.model)?;
        let collect = async {
            let rows = self.sync().await?;
            Ok(join_all(
                rows.into_iter()
                    .filter(|r| r.authorized && r.provider == provider)
                    .map(|row| async move {
                        let authorized = self
                            .models(&row)
                            .await
                            .is_ok_and(|models| models.iter().any(|model| model.id == input.model));
                        BrokerConnection {
                            id: row.id,
                            authorized,
                            preferred: row.preferred,
                        }
                    }),
            )
            .await)
        };
        tokio::select! {biased;_=self.stop.cancelled()=>Err(Error::Interrupted),_=input.cancel.cancelled()=>Err(Error::Interrupted),result=collect=>result}
    }
    async fn request(&self, connection_id: &str, input: ModelInput) -> Result<ModelOutput, Error> {
        let model = input.model.clone();
        self.require_model_policy(&model).await?;
        let request = self.request_bound(connection_id, input);
        tokio::pin!(request);
        let mut lease = tokio::time::interval(Duration::from_secs(5));
        lease.tick().await;
        loop {
            tokio::select! {result=&mut request=>return result,_=lease.tick()=>self.require_model_policy(&model).await?}
        }
    }
    fn switched(&self, root_id: &str, previous: Option<&str>, next: &str) {
        let name = lock(&self.names)
            .get(next)
            .cloned()
            .unwrap_or_else(|| "Connected account".into());
        let _ = self.notices.send(AccountNotice {
            root_id: root_id.into(),
            connection_id: next.into(),
            name,
            switched: previous.is_some(),
        });
    }
}
