//! Where one managed request runs: on an unlimited plan the account bought,
//! or on Zuse credits. [`Inference::route`] is the only place that decides
//! it, and the launch catalog's "Unlimited" marks come from the same
//! [`PlanUpstream`], so the picker and the request never disagree on purpose.
//!
//! Whether a chat may run the model at all follows
//! [`zuse_protocol::model_offer::offered`]: a cloud computer may run every
//! credit model; the user's own computer only what the plan covers, and never
//! on credits. A plan-only model runs only on the plan, wherever it is asked.
use super::*;
use std::collections::BTreeSet;
use zuse_protocol::model_offer::{self, Placement};

/// A chat on the user's own computer asked for a model the plan does not
/// cover. Credit models run only on cloud computers.
pub const CLOUD_ONLY: &str = "managed_inference_cloud_only";
/// The plan covers the model but cannot serve it right now. A local request
/// never falls back to credits, so it fails instead.
pub const PLAN_UNAVAILABLE: &str = "managed_inference_plan_unavailable";
/// A cloud chat asked for a plan-only model its account's plan does not
/// cover: it is not offered there, as for a model the catalog does not list.
pub const PLAN_ONLY: &str = "inference_model_unavailable";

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

/// The models an account's plan covers ([`Inference::covered`]). Reading it
/// takes a database connection of its own and may call the plan's API, so the
/// catalogs take it as a value: read it before a connection or a transaction
/// is open, never while one is held.
#[derive(Default)]
pub(crate) struct Covered {
    pub(super) models: BTreeSet<String>,
    /// The plan could not be read just now, so `models` is empty.
    unread: bool,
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
        let plan_only = model.plan_only;
        let credential = match &self.plan {
            // Closed models stop here: they never reach the plan upstream.
            Some(plan) if model_offer::plan_eligible(&model.id) => {
                plan.credential(owner, &model.id).await
            }
            _ => Ok(None),
        };
        match credential {
            Ok(Some(credential)) if model_offer::offered(placement, &id, true, plan_only) => {
                Ok(Route::Plan(credential))
            }
            Ok(_) if model_offer::offered(placement, &id, false, plan_only) => Ok(Route::Credits),
            Ok(_) if placement == Placement::Cloud => Err(ApiError::bad_request(PLAN_ONLY)),
            Ok(_) => Err(ApiError::forbidden(CLOUD_ONLY)),
            // A plan that cannot serve this request right now (provisioning
            // or its API down) never strands a cloud turn: it runs on credits.
            Err(error) if model_offer::offered(placement, &id, false, plan_only) => {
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
                    "Plan unavailable, and this request never runs on credits"
                );
                Err(ApiError::unavailable(PLAN_UNAVAILABLE))
            }
        }
    }

    /// The models a chat at `placement` may see and run, each with whether
    /// the account's plan covers it: the catalog narrowed by `allowed` (the
    /// workspace model policy, empty for every model), then by
    /// [`model_offer::offered`]. The cloud picker, the local list and the
    /// runtime's model list all read this.
    pub(super) fn offered(
        &self,
        plan: &Covered,
        allowed: &[String],
        placement: Placement,
    ) -> Vec<(&Model, bool)> {
        self.offered_now(plan, allowed, placement).0
    }

    /// [`Self::offered`], and whether a plan-only model may be missing only
    /// because the plan could not be read just now.
    pub(super) fn offered_now(
        &self,
        plan: &Covered,
        allowed: &[String],
        placement: Placement,
    ) -> (Vec<(&Model, bool)>, bool) {
        let candidates: Vec<&Model> = self
            .models
            .iter()
            .filter(|model| managed_model_allowed(allowed, &model.id))
            .collect();
        let unread = plan.unread && candidates.iter().any(|model| model.plan_only);
        let offered = candidates
            .into_iter()
            .filter_map(|model| {
                let covered = plan.models.contains(&model.id);
                model_offer::offered(
                    placement,
                    &format!("managed/{}", model.id),
                    covered,
                    model.plan_only,
                )
                .then_some((model, covered))
            })
            .collect();
        (offered, unread)
    }

    /// The catalog's models `owner`'s plan covers. An error only loses the
    /// marks: the models still show as Credits, and plan-only models are
    /// hidden. [`Covered`] remembers that the read failed.
    pub(crate) async fn covered(&self, owner: &str) -> Covered {
        let Some(plan) = self.plan.as_ref().filter(|_| self.authorize(owner).is_ok()) else {
            return Covered::default();
        };
        let models: Vec<&str> = self
            .models
            .iter()
            .map(|model| model.id.as_str())
            .filter(|model| model_offer::plan_eligible(model))
            .collect();
        match plan.covered(owner, &models).await {
            Ok(models) => Covered {
                models,
                unread: false,
            },
            Err(error) => {
                tracing::warn!(code = error.code, "Unlimited model marks unavailable");
                Covered {
                    models: BTreeSet::new(),
                    unread: true,
                }
            }
        }
    }
}
