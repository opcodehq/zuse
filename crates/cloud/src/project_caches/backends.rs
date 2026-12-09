//! Preparation adapters are explicitly registered per provider. Ordinary machine
//! support or a database capability row never supplies a missing cache adapter.
use super::{source::Bundles, worker::*, *};
use async_trait::async_trait;
use std::{collections::BTreeMap, sync::Arc};
use zuse_protocol::cloud_computers::ProviderId;

pub(crate) struct Registry {
    providers: BTreeMap<ProviderId, Arc<dyn PreparationBackend>>,
    bundles: Arc<dyn Bundles>,
}
impl Registry {
    pub fn new(bundles: Arc<dyn Bundles>) -> Self {
        Self {
            providers: BTreeMap::new(),
            bundles,
        }
    }
    pub fn register(
        &mut self,
        provider: ProviderId,
        backend: Arc<dyn PreparationBackend>,
    ) -> Result<(), ApiError> {
        if self.providers.contains_key(&provider) {
            return Err(ApiError::conflict(
                "project_cache_provider_already_configured",
            ));
        }
        self.providers.insert(provider, backend);
        Ok(())
    }
}
#[async_trait]
impl PreparationBackend for Registry {
    async fn reap_source(&self, now: i64) -> Result<bool, ApiError> {
        self.bundles.reap(now).await
    }
    async fn resolve(&self, request: &Request) -> Result<Vec<PreparationPlan>, ApiError> {
        let mut plans = Vec::new();
        for (provider, backend) in &self.providers {
            for plan in backend.resolve(request).await? {
                if plan.identity.provider != *provider {
                    return Err(ApiError::conflict("project_cache_provider_scope_mismatch"));
                }
                plans.push(plan);
            }
        }
        Ok(plans)
    }
    async fn step(&self, operation: &Operation, mode: StepMode) -> Result<StepResult, ApiError> {
        self.providers
            .get(&operation.plan.identity.provider)
            .ok_or_else(|| ApiError::unavailable("project_cache_provider_not_supported"))?
            .step(operation, mode)
            .await
    }
}
