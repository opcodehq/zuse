use super::lifecycle::{self, State};
use super::*;
use crate::billing::native::ModelReservation;

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Every provider keeps a chat's text at least this long after a request.
const KEPT_MS: i64 = 5 * 60_000;

fn billing_id(id: &str) -> String {
    format!("inference:{id}")
}

pub(super) struct Admission<'a> {
    pub owner: &'a str,
    pub id: &'a str,
    pub chat: &'a str,
    pub model: &'a Model,
    pub estimate: i64,
    pub workload: Option<&'a InferenceGrant>,
    /// Runs on the account's plan: no credit hold, never charged, and
    /// outside the credit spend limits.
    pub plan: bool,
}

/// What one request used and is charged: as the model's provider reported it
/// at the end of the reply, or, for a reply its reader stopped, as counted
/// here up to the Stop.
pub(super) struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub charge_micros: i64,
}

#[async_trait::async_trait]
pub(super) trait Ledger: Send + Sync {
    async fn admit(&self, admission: Admission<'_>) -> Result<(), ApiError>;
    async fn streaming(&self, owner: &str, id: &str) -> Result<(), ApiError>;
    async fn complete(&self, owner: &str, id: &str, usage: Usage) -> Result<(), ApiError>;
    async fn release(&self, owner: &str, id: &str) -> Result<(), ApiError>;
    async fn reconcile(&self, owner: &str, id: &str) -> Result<(), ApiError>;
    /// The input tokens of the chat's last request to `model` whose text the
    /// provider still keeps.
    async fn kept(&self, _owner: &str, _chat: &str, _model: &str) -> Result<u64, ApiError> {
        Ok(0)
    }
    async fn upstream_id(&self, _owner: &str, _id: &str, _upstream: &str) -> Result<(), ApiError> {
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Database(pub Store);
#[async_trait::async_trait]
impl Ledger for Database {
    async fn admit(&self, admission: Admission<'_>) -> Result<(), ApiError> {
        let Admission {
            owner,
            id,
            chat,
            model,
            estimate,
            workload,
            plan,
        } = admission;
        // The unique insert is the execution fence; billing idempotency alone is insufficient.
        let mut tx = self.0.inference_pool().begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 66))")
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        if let Some(grant) = workload {
            if grant.owner != owner {
                return Err(ApiError::forbidden("inference_workload_scope_mismatch"));
            }
            grant.validate_tx(&mut tx).await?;
        }
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_inference_requests WHERE account_id=$1 AND request_id=$2)")
            .bind(owner).bind(id).fetch_one(&mut *tx).await?;
        if exists {
            return Err(ApiError::conflict("inference_request_already_exists"));
        }
        let (active, recent): (i64, i64) = sqlx::query_as(&format!("SELECT (SELECT count(*) FROM zuse_inference_requests WHERE account_id=$1 AND state IN {}), (SELECT count(*) FROM zuse_inference_requests WHERE account_id=$1 AND created_at>$2)", lifecycle::ACTIVE_SQL))
            .bind(owner).bind(now() - 60_000).fetch_one(&mut *tx).await?;
        if active >= lifecycle::ACTIVE_LIMIT {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "inference_owner_active_limit",
            ));
        }
        if recent >= lifecycle::ADMISSIONS_PER_MINUTE {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "inference_owner_rate_limit",
            ));
        }
        // The owner lock serializes all computers against the same budget.
        // Outstanding/uncertain work consumes its full reservation until released.
        if let Some(grant) = workload {
            for (computer, limit, code) in [
                (
                    Some(grant.computer.as_str()),
                    10_000_000i64,
                    "inference_computer_spend_limit",
                ),
                (None, 50_000_000i64, "inference_owner_spend_limit"),
            ] {
                let (spent, recent): (i64, i64) = sqlx::query_as("SELECT coalesce(sum(CASE WHEN state='released' THEN 0 WHEN state='settled' THEN actual_micros ELSE estimate_micros END),0)::bigint, count(*) FILTER (WHERE created_at>$3) FROM zuse_inference_requests WHERE account_id=$1 AND NOT plan_covered AND ($2::text IS NULL OR computer_id=$2) AND (created_at>$4 OR state NOT IN ('settled','released'))")
                    .bind(owner).bind(computer).bind(now()-60_000).bind(now()-86_400_000).fetch_one(&mut *tx).await?;
                if !plan && spent.saturating_add(estimate) > limit {
                    return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, code));
                }
                if computer.is_some() && recent >= 20 {
                    return Err(ApiError::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        "inference_computer_rate_limit",
                    ));
                }
            }
        }
        let result = sqlx::query("INSERT INTO zuse_inference_requests(account_id,request_id,chat_id,model,price_version,state,created_at,estimate_micros,plan_covered) VALUES($1,$2,$3,$4,$5,'reserving',$6,$7,$8) ON CONFLICT DO NOTHING")
            .bind(owner).bind(id).bind(chat).bind(&model.id).bind(&model.price_version).bind(now()).bind(estimate).bind(plan).execute(&mut *tx).await?;
        if result.rows_affected() != 1 {
            return Err(ApiError::conflict("inference_request_already_exists"));
        }
        if let Some(grant) = workload {
            sqlx::query("UPDATE zuse_inference_requests SET computer_id=$3 WHERE account_id=$1 AND request_id=$2")
                .bind(owner).bind(id).bind(&grant.computer).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        if plan {
            // Nothing to hold: the plan pays upstream, and credits are untouched.
            if let Err(error) = self.dispatch(owner, id, workload).await {
                let _ = self.record(owner, id, State::Released).await;
                return Err(error);
            }
            return Ok(());
        }
        let reservation = ModelReservation {
            request_id: billing_id(id),
            chat_id: chat.into(),
            model: model.id.clone(),
            estimate_micros: estimate,
            member: workload.and_then(|grant| grant.member()).map(str::to_owned),
        };
        if let Err(error) = self
            .0
            .reserve_hosted_model(owner, &reservation, now())
            .await
        {
            // An ambiguous reservation failure remains available to reconciliation.
            let _ = self.record(owner, id, State::ReservationUnknown).await;
            return Err(error);
        }
        if let Err(error) = self.dispatch(owner, id, workload).await {
            if self
                .0
                .release_hosted_model(owner, &billing_id(id))
                .await
                .is_ok()
            {
                let _ = self.record(owner, id, State::Released).await;
            }
            return Err(error);
        }
        Ok(())
    }
    async fn streaming(&self, owner: &str, id: &str) -> Result<(), ApiError> {
        self.record(owner, id, State::Streaming).await
    }
    async fn reconcile(&self, owner: &str, id: &str) -> Result<(), ApiError> {
        // A request already settling or releasing keeps its outcome.
        self.advance(owner, id, State::Reconciliation)
            .await
            .map(drop)
    }
    async fn release(&self, owner: &str, id: &str) -> Result<(), ApiError> {
        self.record(owner, id, State::Releasing).await?;
        self.settle(owner, id, None).await
    }
    async fn complete(&self, owner: &str, id: &str, usage: Usage) -> Result<(), ApiError> {
        if usage.charge_micros < 0 {
            return Err(ApiError::bad_request("invalid_inference_usage"));
        }
        let input = i64::try_from(usage.input_tokens)
            .map_err(|_| ApiError::bad_request("invalid_inference_usage"))?;
        let output = i64::try_from(usage.output_tokens)
            .map_err(|_| ApiError::bad_request("invalid_inference_usage"))?;
        // Recording usage and selecting its settlement outcome commit together.
        let state: Option<String> = sqlx::query_scalar(
            "UPDATE zuse_inference_requests SET state=CASE WHEN $5<=estimate_micros THEN 'settling' ELSE 'reconciliation' END,input_tokens=$3,output_tokens=$4,actual_micros=$5 WHERE account_id=$1 AND request_id=$2 AND state=ANY($7) AND (actual_micros IS NULL OR (input_tokens=$3 AND output_tokens=$4 AND actual_micros=$5)) AND ($5>estimate_micros OR created_at>$6) RETURNING state"
        ).bind(owner).bind(id).bind(input).bind(output).bind(usage.charge_micros).bind(now() - lifecycle::HOLD_MS).bind(State::Settling.predecessor_names()).fetch_optional(self.0.inference_pool()).await?;
        match state.as_deref().and_then(State::parse) {
            Some(State::Settling) => self.settle(owner, id, Some(usage.charge_micros)).await,
            Some(_) => Err(ApiError::unavailable("inference_usage_exceeds_reservation")),
            None => Err(ApiError::conflict("inference_request_closed")),
        }
    }
    async fn kept(&self, owner: &str, chat: &str, model: &str) -> Result<u64, ApiError> {
        let input: Option<i64> = sqlx::query_scalar("SELECT input_tokens FROM zuse_inference_requests WHERE account_id=$1 AND chat_id=$2 AND model=$3 AND created_at>$4 AND input_tokens IS NOT NULL ORDER BY created_at DESC LIMIT 1")
            .bind(owner).bind(chat).bind(model).bind(now() - KEPT_MS).fetch_optional(self.0.inference_pool()).await?;
        Ok(input.and_then(|tokens| tokens.try_into().ok()).unwrap_or(0))
    }
    async fn upstream_id(&self, owner: &str, id: &str, upstream: &str) -> Result<(), ApiError> {
        sqlx::query("UPDATE zuse_inference_requests SET upstream_request_id=$3 WHERE account_id=$1 AND request_id=$2").bind(owner).bind(id).bind(upstream).execute(self.0.inference_pool()).await?;
        Ok(())
    }
}

impl Database {
    /// Apply `to` if the lifecycle allows it from the current state. False
    /// means the request is elsewhere in its lifecycle.
    async fn advance(&self, owner: &str, id: &str, to: State) -> Result<bool, ApiError> {
        let updated = sqlx::query("UPDATE zuse_inference_requests SET state=$3 WHERE account_id=$1 AND request_id=$2 AND state=ANY($4)")
            .bind(owner).bind(id).bind(to.as_str()).bind(to.predecessor_names()).execute(self.0.inference_pool()).await?;
        Ok(updated.rows_affected() == 1)
    }
    async fn record(&self, owner: &str, id: &str, to: State) -> Result<(), ApiError> {
        if self.advance(owner, id, to).await? {
            Ok(())
        } else {
            Err(ApiError::conflict("inference_request_closed"))
        }
    }
    /// Whether the request ran on the account's plan, so billing never saw it.
    async fn plan_covered(&self, owner: &str, id: &str) -> Result<bool, ApiError> {
        Ok(sqlx::query_scalar("SELECT plan_covered FROM zuse_inference_requests WHERE account_id=$1 AND request_id=$2")
            .bind(owner).bind(id).fetch_optional(self.0.inference_pool()).await?.unwrap_or(false))
    }
    async fn settle(&self, owner: &str, id: &str, actual: Option<i64>) -> Result<(), ApiError> {
        if self.plan_covered(owner, id).await? {
            let to = if actual.is_some() {
                State::Settled
            } else {
                State::Released
            };
            return self.record(owner, id, to).await;
        }
        let charged = match actual {
            Some(actual) => match self
                .0
                .settle_hosted_model(owner, &billing_id(id), actual)
                .await
            {
                Ok(()) => true,
                Err(error) if error.code == "model_billing_window_closed" => {
                    self.0.release_hosted_model(owner, &billing_id(id)).await?;
                    false
                }
                Err(error) => return Err(error),
            },
            None => {
                self.0.release_hosted_model(owner, &billing_id(id)).await?;
                false
            }
        };
        self.record(
            owner,
            id,
            if charged {
                State::Settled
            } else {
                State::Released
            },
        )
        .await
    }
    /// Maintenance may retire an abandoned admission while billing is still
    /// returning. Only the winner of this transition may dispatch upstream.
    pub(super) async fn dispatch(
        &self,
        owner: &str,
        id: &str,
        workload: Option<&InferenceGrant>,
    ) -> Result<(), ApiError> {
        let mut tx = self.0.inference_pool().begin().await?;
        // Same lock as policy_put, including the no-policy-row case.
        if let Some(org) = owner.strip_prefix("organization:") {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68150))")
                .bind(org)
                .execute(&mut *tx)
                .await?;
        }
        if let Some(grant) = workload {
            grant.validate_tx(&mut tx).await?;
        }
        let model: Option<String> = sqlx::query_scalar(
            "SELECT model FROM zuse_inference_requests WHERE account_id=$1 AND request_id=$2",
        )
        .bind(owner)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let allowed = workspace_allowed_models(&mut tx, owner).await?;
        if model
            .as_deref()
            .is_some_and(|model| !managed_model_allowed(&allowed, model))
        {
            return Err(ApiError::forbidden("workspace_model_not_allowed"));
        }
        // Acquire the row before sampling wall-clock expiry, including lock waits.
        sqlx::query("SELECT request_id FROM zuse_inference_requests WHERE account_id=$1 AND request_id=$2 FOR UPDATE")
            .bind(owner).bind(id).fetch_optional(&mut *tx).await?;
        let updated = sqlx::query("UPDATE zuse_inference_requests SET state=$3 WHERE account_id=$1 AND request_id=$2 AND state=ANY($4) AND created_at>(extract(epoch FROM clock_timestamp())*1000)::bigint-$5 AND ($6::bigint IS NULL OR extract(epoch from clock_timestamp())<$6)")
            .bind(owner).bind(id).bind(State::Dispatching.as_str()).bind(State::Dispatching.predecessor_names()).bind(lifecycle::HOLD_MS).bind(workload.map(|grant| grant.exp)).execute(&mut *tx).await?;
        tx.commit().await?;
        if updated.rows_affected() != 1 {
            return Err(ApiError::conflict("inference_admission_retired"));
        }
        Ok(())
    }
}

impl Store {
    /// Retry durable billing outcomes without ever dispatching another generation.
    /// Each replica claims distinct rows, so recovery never runs twice at once.
    pub async fn reconcile_inference(&self) -> Result<(), ApiError> {
        let candidates: Vec<(String, String)> = sqlx::query_as("SELECT account_id,request_id FROM zuse_inference_requests WHERE state NOT IN ('settled','released') AND created_at<$1 AND next_attempt_at<=$2 ORDER BY next_attempt_at,created_at LIMIT 100")
            .bind(now() - lifecycle::RECOVERY_GRACE_MS).bind(now()).fetch_all(self.inference_pool()).await?;
        let ledger = Database(self.clone());
        for (owner, id) in candidates {
            // A session advisory lock owns this one row until its work
            // finishes, including slow billing calls, without holding a pool
            // connection: ledger operations take their own. Cancellation
            // drops (and so releases) it. Do not hold a row lock either.
            let Some(claim) = crate::db::session_lock::SessionLocks::shared(self.inference_pool())
                .try_lock(
                    crate::db::session_lock::LockKey::new(format!("{owner}/{id}"), 87),
                    "inference_recovery_busy",
                )
                .await?
            else {
                continue;
            };
            let row: Option<(String, Option<i64>, i64, i64, bool)> = sqlx::query_as("UPDATE zuse_inference_requests SET next_attempt_at=$3 WHERE account_id=$1 AND request_id=$2 AND state NOT IN ('settled','released') AND next_attempt_at<=$4 RETURNING state,actual_micros,estimate_micros,created_at,plan_covered")
                .bind(&owner).bind(&id).bind(now()+60_000).bind(now()).fetch_optional(self.inference_pool()).await?;
            let Some((state, actual, estimate, created, plan)) = row else {
                continue;
            };
            let Some(state) = State::parse(&state).filter(|s| !s.is_final()) else {
                continue;
            };
            let expired = created <= now() - lifecycle::HOLD_MS;
            let result = async {
                match actual {
                    Some(actual) if actual <= estimate => {
                        if state != State::Settling {
                            ledger.record(&owner, &id, State::Settling).await?;
                        }
                        ledger.settle(&owner, &id, Some(actual)).await
                    }
                    // Usage above the reservation is waived once its hold expires.
                    Some(_) if expired => {
                        ledger.record(&owner, &id, State::Releasing).await?;
                        ledger.settle(&owner, &id, None).await
                    }
                    Some(_) => Ok(()),
                    None if state == State::Releasing => ledger.settle(&owner, &id, None).await,
                    None if matches!(
                        state,
                        State::Reserving | State::ReservationUnknown | State::AdmissionRetired
                    ) || expired =>
                    {
                        // Fence the admission first so a late reservation cannot dispatch,
                        // then return any hold. Unverified work is never charged.
                        ledger.record(&owner, &id, State::AdmissionRetired).await?;
                        if plan
                            || self
                                .try_release_hosted_model(&owner, &billing_id(&id))
                                .await?
                            || created <= now() - lifecycle::ABANDON_MS
                        {
                            ledger.record(&owner, &id, State::Released).await?;
                        }
                        Ok(())
                    }
                    None => ledger
                        .advance(&owner, &id, State::Reconciliation)
                        .await
                        .map(drop),
                }
            }
            .await;
            if let Err(error) = result {
                tracing::warn!(code = error.code, "Inference billing recovery deferred");
            }
            drop(claim);
        }
        Ok(())
    }
}
