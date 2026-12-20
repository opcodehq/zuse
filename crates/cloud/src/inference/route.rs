//! Where one managed request runs: on an unlimited plan the account bought,
//! or on Zuse credits. [`Inference::route`] is the only place that decides
//! it, and the launch catalog's "Unlimited" marks come from the same
//! [`PlanUpstream`], so the picker and the request never disagree on purpose.
//!
//! Whether a chat may run the model at all follows
//! [`zuse_protocol::model_offer::offered`]: a cloud computer may run every
//! credit model; the user's own computer only what the plan covers, and never
//! on credits.
use super::*;
use std::collections::BTreeSet;
use zuse_protocol::model_offer::{self, Placement};

/// A chat on the user's own computer asked for a model the plan does not
/// cover. Credit models run only on cloud computers.
pub const CLOUD_ONLY: &str = "managed_inference_cloud_only";
/// The plan covers the model but cannot serve it right now. A local request
/// never falls back to credits, so it fails instead.
pub const PLAN_UNAVAILABLE: &str = "managed_inference_plan_unavailable";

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

    /// Where `model` runs for `owner` from `placement`. A cloud computer
    /// falls back to credits whenever the plan cannot serve it; the user's
    /// own computer is refused instead, because credits are Cloud only.
    pub(super) async fn route(
        &self,
        owner: &str,
        model: &Model,
        placement: Placement,
    ) -> Result<Route, ApiError> {
        let id = format!("managed/{}", model.id);
        let credential = match &self.plan {
            // Closed models stop here: they never reach the plan upstream.
            Some(plan) if model_offer::plan_eligible(&model.id) => {
                plan.credential(owner, &model.id).await
            }
            _ => Ok(None),
        };
        match credential {
            Ok(Some(credential)) if model_offer::offered(placement, &id, true) => {
                Ok(Route::Plan(credential))
            }
            Ok(_) if model_offer::offered(placement, &id, false) => Ok(Route::Credits),
            Ok(_) => Err(ApiError::forbidden(CLOUD_ONLY)),
            // A plan that cannot serve this request right now (provisioning
            // or its API down) never strands a cloud turn: it runs on credits.
            Err(error) if model_offer::offered(placement, &id, false) => {
                tracing::warn!(
                    code = error.code,
                    model = %model.id,
                    "Plan unavailable, running this request on credits"
                );
                Ok(Route::Credits)
            }
            Err(error) => {
                tracing::warn!(
                    code = error.code,
                    model = %model.id,
                    "Plan unavailable for a request from the user's own computer"
                );
                Err(ApiError::unavailable(PLAN_UNAVAILABLE))
            }
        }
    }

    /// The credit models `owner`'s plan covers, for the picker's marks. An
    /// error only loses the marks: the models still show as Credits.
    pub(super) async fn unlimited(&self, owner: &str, models: &[&str]) -> BTreeSet<String> {
        let Some(plan) = &self.plan else {
            return BTreeSet::new();
        };
        let models: Vec<&str> = models
            .iter()
            .copied()
            .filter(|model| model_offer::plan_eligible(model))
            .collect();
        match plan.covered(owner, &models).await {
            Ok(covered) => covered,
            Err(error) => {
                tracing::warn!(code = error.code, "Unlimited model marks unavailable");
                BTreeSet::new()
            }
        }
    }
}
