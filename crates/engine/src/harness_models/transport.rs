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
            return cache
                .value
                .clone()
                .ok_or_else(|| failure("model_inventory_unavailable", None));
        }
        let lifetime = self.accounts.lifetime(&connection.id);
        let endpoint =
            self.endpoints[usize::from(connection.provider == Provider::Supergrok)].as_str();
        let fetch = || async {
            let access = self.accounts.access(&connection.id).await?;
            if access.credential.provider != connection.provider {
                return Err(Error::AccountsUnavailable);
            }
            discover(&self.http, &access, endpoint).await
        };
        let load = async {
            match fetch().await {
                // The provider refused the sign-in (a plan change can end
                // it): renew it once, as a turn would, then read again. A
                // sign-in that stays refused needs the person to reconnect.
                Err(error) if refused(&error) => {
                    tracing::warn!(
                        provider = connection.provider.as_str(),
                        ?error,
                        "Model list refused the sign-in; renewing it once"
                    );
                    self.accounts.reauthorize(&connection.id).await?;
                    match fetch().await {
                        Err(error) if refused(&error) => Err(reauthorization_required()),
                        result => result,
                    }
                }
                result => result,
            }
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
                if refused(&error) || matches!(error, Error::Interrupted) {
                    cache.value = None;
                    return Err(error);
                }
                // The list this sign-in last read is better than none.
                cache.value.clone().ok_or(error)
            }
        }
    }
}
impl Transport {
    /// What serves `managed/` models here: a cloud computer's credit models
    /// when it has them, else this computer's Unlimited models.
    pub(super) fn managed_models(&self) -> Option<&crate::harness_managed::ManagedModels> {
        self.managed.get().or_else(|| self.unlimited.get())
    }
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
                .managed_models()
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
            let (model, credential) = self.api.credential(&input.model).await?;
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
        let access = tokio::select! {biased;_=lifetime.cancelled()=>return Err(Error::Interrupted),access=self.accounts.access(connection_id)=>access?};
        let credential = access.credential;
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
                route: access.route,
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
            let managed = self.managed_models().ok_or(Error::AccountsUnavailable)?;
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
            let read = join_all(
                rows.into_iter()
                    .filter(|r| r.authorized && r.provider == provider)
                    .map(|row| async move {
                        let lists = match self.models(&row).await {
                            Ok(models) => Some(models.iter().any(|model| model.id == input.model)),
                            Err(error) if refused(&error) => Some(false),
                            Err(_) => None,
                        };
                        (row, lists)
                    }),
            )
            .await;
            // A list that could not be read says nothing about the model: the
            // provider decides, unless another connection does list it.
            let listed = read.iter().any(|(_, lists)| *lists == Some(true));
            Ok(read
                .into_iter()
                .map(|(row, lists)| BrokerConnection {
                    id: row.id,
                    authorized: lists.unwrap_or(!listed),
                    preferred: row.preferred,
                })
                .collect())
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
/// The provider answered that the credential is not (or no longer) valid.
fn refused(error: &Error) -> bool {
    matches!(
        error,
        Error::Model {
            status: Some(401 | 403),
            ..
        }
    )
}
pub(crate) fn reauthorization_required() -> Error {
    Error::Model {
        code: "model_reauthorization_required".into(),
        status: Some(401),
    }
}
