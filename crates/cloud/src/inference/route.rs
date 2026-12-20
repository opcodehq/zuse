//! Where one managed request runs: on an unlimited plan the account bought,
//! or on Zuse credits. [`Inference::route`] is the only place that decides
//! it, and the launch catalog's "Unlimited" marks come from the same
//! [`PlanUpstream`], so the picker and the request never disagree on purpose.
use super::*;
use std::collections::BTreeSet;

/// An upstream that serves some models under a flat plan an account bought
/// (the Boundless add-on). Every model it does not cover runs on credits.
#[async_trait::async_trait]
pub trait PlanUpstream: Send + Sync {
    /// Which of `models` `owner`'s plan covers right now. Never provisions.
    async fn covered(&self, owner: &str, models: &[&str]) -> Result<BTreeSet<String>, ApiError>;
    /// The credential that runs `model` for `owner` on the plan, provisioned
    /// on first use, or `None` when the request runs on credits.
    async fn credential(
        &self,
        owner: &str,
        model: &str,
    ) -> Result<Option<PlanCredential>, ApiError>;
}

pub struct PlanCredential {
    pub key: Zeroizing<String>,
    pub endpoint: String,
    /// The plan's own id for the requested model, sent upstream in its place.
    pub model: String,
}

pub(super) enum Route {
    Credits,
    Plan(PlanCredential),
}

impl Inference {
    /// Attach the plan upstream. Without one every request runs on credits.
    pub fn with_plan(mut self, plan: Arc<dyn PlanUpstream>) -> Self {
        self.plan = Some(plan);
        self
    }

    pub(super) async fn route(&self, owner: &str, model: &Model) -> Result<Route, ApiError> {
        let Some(plan) = &self.plan else {
            return Ok(Route::Credits);
        };
        // A plan that cannot serve this request right now (provisioning or
        // its API down) never strands the account: the turn runs on credits.
        match plan.credential(owner, &model.id).await {
            Ok(credential) => Ok(credential.map_or(Route::Credits, Route::Plan)),
            Err(error) => {
                tracing::warn!(
                    code = error.code,
                    model = %model.id,
                    "Plan unavailable, running this request on credits"
                );
                Ok(Route::Credits)
            }
        }
    }

    /// The models `owner` may see and run, each with whether its plan covers
    /// it: the catalog narrowed by `allowed` (the workspace model policy,
    /// empty for every model), minus plan-only models the plan does not
    /// cover. The picker and the runtime's model list both read this.
    pub(super) async fn offered(&self, owner: &str, allowed: &[String]) -> Vec<(&Model, bool)> {
        let candidates: Vec<&Model> = self
            .models
            .iter()
            .filter(|model| managed_model_allowed(allowed, &model.id))
            .collect();
        let ids: Vec<&str> = candidates.iter().map(|model| model.id.as_str()).collect();
        let unlimited = self.unlimited(owner, &ids).await;
        candidates
            .into_iter()
            .filter_map(|model| {
                let covered = unlimited.contains(&model.id);
                (covered || !model.plan_only).then_some((model, covered))
            })
            .collect()
    }

    /// The credit models `owner`'s plan covers, for the picker's marks. An
    /// error only loses the marks: the models still show as Credits, and
    /// plan-only models are hidden.
    pub(super) async fn unlimited(&self, owner: &str, models: &[&str]) -> BTreeSet<String> {
        let Some(plan) = &self.plan else {
            return BTreeSet::new();
        };
        match plan.covered(owner, models).await {
            Ok(covered) => covered,
            Err(error) => {
                tracing::warn!(code = error.code, "Unlimited model marks unavailable");
                BTreeSet::new()
            }
        }
    }
}
