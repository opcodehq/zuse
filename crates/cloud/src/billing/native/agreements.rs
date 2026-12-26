//! Workspace deals reuse the native subscription authority. Included machine
//! minutes are host terms: each projected period records them as its allowance.
use super::*;
use brokeboy::core::decimal::Decimal;
use zuse_protocol::workspace_agreement::{AgreementAssignment, WorkspaceAgreement};

fn micros(value: &Value) -> Result<i64, ApiError> {
    let amount = value
        .as_str()
        .ok_or_else(|| ApiError::conflict("billing_agreement_catalog_mismatch"))?
        .parse::<Decimal>()
        .map_err(failure)?
        .scaled();
    i64::try_from(amount).map_err(|_| ApiError::conflict("billing_agreement_catalog_mismatch"))
}

pub(super) fn require_regular_terms(terms: &WorkspaceAgreement) -> Result<(), ApiError> {
    if terms.seat_price_id.is_some() || terms.seat_price_micros.is_some() {
        return Err(ApiError::bad_request("workspace_seat_pricing_unavailable"));
    }
    Ok(())
}

pub(super) fn require_regular_catalog(catalog: &Value) -> Result<(), ApiError> {
    if catalog["plans"]
        .as_array()
        .is_some_and(|plans| plans.iter().any(|plan| !plan["seatPriceId"].is_null()))
    {
        return Err(ApiError::bad_request("workspace_seat_pricing_unavailable"));
    }
    Ok(())
}

pub(super) fn validate_plan(terms: &WorkspaceAgreement, plan: &Value) -> Result<(), ApiError> {
    if terms.seat_price_micros.is_some()
        && (plan["seatPriceId"].as_str() != terms.seat_price_id.as_deref()
            || plan["stripePriceId"].as_str().is_none())
    {
        return Err(ApiError::conflict("billing_agreement_catalog_mismatch"));
    }
    if terms.seat_price_id.is_none() && !plan["seatPriceId"].is_null() {
        return Err(ApiError::conflict("billing_agreement_catalog_mismatch"));
    }
    if !terms.valid()
        || plan["id"] != terms.plan_id
        || plan["currency"] != "usd"
        || plan["public"] != false
        || plan["kind"] != "subscription"
        || plan["interval"] != terms.interval.as_str()
        || micros(&plan["amount"])? != terms.price_micros
        || plan["stripeMeterPriceIds"]
            .as_object()
            .is_some_and(|m| !m.is_empty())
    {
        return Err(ApiError::conflict("billing_agreement_catalog_mismatch"));
    }
    // Machine minutes are counted by the host, never granted as a catalog item.
    if plan["items"]
        .as_array()
        .is_none_or(|items| !items.is_empty())
    {
        return Err(ApiError::conflict("billing_agreement_catalog_mismatch"));
    }
    Ok(())
}

impl BillingControl {
    /// The workspace's negotiated agreement in effect at `now`, if any.
    /// Without one the workspace buys the public plans at checkout.
    pub async fn workspace_agreement(
        &self,
        owner: &str,
        now: i64,
    ) -> Result<Option<WorkspaceAgreement>, ApiError> {
        let installed: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL",
        )
        .await?;
        if !installed {
            return Ok(None);
        }
        let row: Option<(Value, Option<i64>)> = sqlx::query_as("SELECT t.terms,a.ends_at FROM zuse_brokeboy_workspace_agreements a JOIN zuse_brokeboy_agreement_terms t USING(plan_id) WHERE a.account_id=$1 AND a.effective_at<=$2 ORDER BY a.effective_at DESC LIMIT 1")
            .bind(owner).bind(now).fetch_optional(&self.pool).await?;
        row.map(|(terms, _)| {
            serde_json::from_value(terms)
                .map_err(|_| ApiError::unavailable("workspace_agreement_invalid"))
        })
        .transpose()
    }
    pub async fn require_workspace_capability(
        &self,
        owner: &str,
        capability: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let terms = self.workspace_agreement(owner, now).await?;
        let installed: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL",
        )
        .await?;
        if installed {
            let end:Option<Option<i64>> = sqlx::query_scalar("SELECT ends_at FROM zuse_brokeboy_workspace_agreements WHERE account_id=$1 AND effective_at<=$2 ORDER BY effective_at DESC LIMIT 1").bind(owner).bind(now).fetch_optional(&self.pool).await?;
            if end.flatten().is_some_and(|end| end <= now) {
                return Err(ApiError::forbidden("workspace_agreement_expired"));
            }
        }
        // Public plans include every capability; an agreement lists its own.
        let allowed = match (capability, &terms) {
            ("checkout", _) => true,
            (_, None) => matches!(
                capability,
                "own-machines" | "byok" | "hosted-compute" | "hosted-models"
            ),
            ("own-machines", Some(t)) => t.capabilities.own_machines,
            ("byok", Some(t)) => t.capabilities.byok,
            ("hosted-compute", Some(t)) => t.capabilities.hosted_compute,
            ("hosted-models", Some(t)) => t.capabilities.hosted_models,
            _ => false,
        };
        if allowed {
            if let Some(terms) = terms
                .as_ref()
                .filter(|_| matches!(capability, "own-machines" | "byok"))
            {
                if !self
                    .workspace_platform_paid(owner, &terms.plan_id, now)
                    .await?
                {
                    return Err(ApiError::forbidden(
                        "workspace_platform_subscription_required",
                    ));
                }
            }
            Ok(())
        } else {
            Err(ApiError::forbidden("workspace_capability_unavailable"))
        }
    }
    pub async fn workspace_platform_paid(
        &self,
        owner: &str,
        plan: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_entitlements WHERE account_id=$1 AND offer_id=$2 AND status IN ('active','ended') AND paid_through>$3)").bind(owner).bind(plan).bind(now).fetch_one(&self.pool).await.map_err(Into::into)
    }
    pub(super) async fn expire_workspace_agreement(
        &self,
        owner: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let installed: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL",
        )
        .await?;
        if !installed {
            return Ok(());
        }
        let expired:Option<(String,Option<i64>)>=sqlx::query_as("SELECT plan_id,ends_at FROM zuse_brokeboy_workspace_agreements WHERE account_id=$1 AND effective_at<=$2 ORDER BY effective_at DESC LIMIT 1").bind(owner).bind(now).fetch_optional(&self.pool).await?;
        let Some((plan, Some(end))) = expired else {
            return Ok(());
        };
        if end > now {
            return Ok(());
        }
        let native = self
            .native_for(owner)
            .await?
            .ok_or_else(|| ApiError::unavailable("embedded_billing_disabled"))?;
        let subs = native
            .engine
            .call("subscriptions.list", json!({"customerId":owner}))
            .await
            .map_err(failure)?;
        for sub in subs
            .as_array()
            .ok_or_else(|| ApiError::unavailable("invalid_billing_result"))?
        {
            if sub["plan"]["id"] == plan
                && matches!(
                    sub["status"].as_str(),
                    Some("active" | "trialing" | "past_due" | "paused")
                )
            {
                let id = text(sub, "id")?;
                let key = format!("agreement-expire:{end}:{id}");
                let operation=self.native_payment(owner,&key,"subscriptions.cancel",json!({"customerId":owner,"subscriptionId":id,"immediately":true,"idempotencyKey":key})).await?;
                commerce::completed(&operation)?;
            }
        }
        Ok(())
    }
    pub(super) async fn workspace_seat_payload(
        &self,
        owner: &str,
        terms: &WorkspaceAgreement,
        quantity: Option<u32>,
    ) -> Result<Value, ApiError> {
        let Some(price) = &terms.seat_price_id else {
            return Ok(Value::Null);
        };
        let count = match quantity {
            Some(count) => count,
            None => {
                use crate::github::native::organizations::Directory;
                let org = owner
                    .strip_prefix("organization:")
                    .ok_or_else(|| ApiError::bad_request("workspace_scope_required"))?;
                let config = crate::config::Config::from_env()
                    .map_err(|_| ApiError::unavailable("organizations_not_configured"))?;
                let roster =
                    crate::github::native::organizations::WorkosDirectory::from_config(&config)?
                        .members(org)
                        .await?;
                u32::try_from(
                    roster
                        .iter()
                        .filter(|m| {
                            m.organization_id == org
                                && m.status == "active"
                                && zuse_protocol::workspace_account::WorkspaceRole::parse(
                                    &m.role.slug,
                                )
                                .is_some_and(|r| r.billable_seat())
                        })
                        .count(),
                )
                .map_err(|_| ApiError::unavailable("workspace_roster_too_large"))?
            }
        };
        let total = i128::from(terms.price_micros)
            + i128::from(terms.seat_price_micros.unwrap_or(0)) * i128::from(count);
        if total > i128::from(zuse_protocol::workspace_agreement::USD_MICROS_LIMIT) {
            return Err(ApiError::bad_request("workspace_seat_total_out_of_range"));
        }
        Ok(json!({"priceId":price,"unitPriceMicros":terms.seat_price_micros,"quantity":count}))
    }
    async fn seat_subscription(
        &self,
        owner: &str,
        terms: &WorkspaceAgreement,
    ) -> Result<Value, ApiError> {
        let native = self
            .native_for(owner)
            .await?
            .ok_or_else(|| ApiError::unavailable("embedded_billing_disabled"))?;
        let subs = native
            .engine
            .call("subscriptions.list", json!({"customerId":owner}))
            .await
            .map_err(failure)?;
        let rows: Vec<_> = subs
            .as_array()
            .ok_or_else(|| ApiError::unavailable("invalid_billing_result"))?
            .iter()
            .filter(|s| {
                s["plan"]["id"] == terms.plan_id
                    && matches!(
                        s["status"].as_str(),
                        Some("active" | "trialing" | "past_due" | "paused")
                    )
            })
            .collect();
        if rows.len() != 1 {
            return Err(ApiError::conflict("workspace_seat_subscription_required"));
        }
        Ok(rows[0].clone())
    }
    pub async fn preview_workspace_seats(
        &self,
        owner: &str,
        count: u32,
        now: i64,
    ) -> Result<Value, ApiError> {
        let Some(terms) = self
            .workspace_agreement(owner, now)
            .await?
            .filter(|terms| terms.seat_price_id.is_some())
        else {
            return Ok(
                json!({"seatBilling":false,"status":"paid","paidSeatQuantity":null,"billableMembers":count,"seatChargeMicros":0}),
            );
        };
        let native = self
            .native_for(owner)
            .await?
            .ok_or_else(|| ApiError::unavailable("embedded_billing_disabled"))?;
        let sub = self.seat_subscription(owner, &terms).await?;
        let payload = self
            .workspace_seat_payload(owner, &terms, Some(count))
            .await?;
        let result=native.engine.call("subscriptions.preview",json!({"customerId":owner,"subscriptionId":sub["id"],"planId":terms.plan_id,"workspaceSeats":payload,"prorationDate":now.div_euclid(300_000)*300,"idempotencyKey":format!("seat-preview:{}",uuid::Uuid::new_v4())})).await.map_err(failure)?;
        commerce::completed(&result)?;
        let actual = result["result"]["paidSeatQuantity"].as_u64().unwrap_or(0);
        Ok(
            json!({"seatBilling":true,"status":if actual>=u64::from(count){"paid"}else{"pending"},"paidSeatQuantity":actual,"billableMembers":count,"amountDueCents":result["result"]["amountDue"],"currency":result["result"]["currency"],"prorationDate":result["result"]["prorationDate"]}),
        )
    }
    pub async fn apply_workspace_seats(
        &self,
        owner: &str,
        count: u32,
        key: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        if key.is_empty() || key.len() > 128 {
            return Err(ApiError::bad_request("invalid_seat_change_key"));
        }
        let Some(terms) = self
            .workspace_agreement(owner, now)
            .await?
            .filter(|terms| terms.seat_price_id.is_some())
        else {
            return self.preview_workspace_seats(owner, count, now).await;
        };
        let sub = self.seat_subscription(owner, &terms).await?;
        let payload = self
            .workspace_seat_payload(owner, &terms, Some(count))
            .await?;
        // native_payment reuses its original durable payload on retry, including
        // this quote date. It must never replace a processor idempotency request
        // with a newer wall-clock date.
        let result=self.native_payment(owner,key,"subscriptions.update",json!({"customerId":owner,"subscriptionId":sub["id"],"planId":terms.plan_id,"workspaceSeats":payload,"prorationDate":now.div_euclid(300_000)*300,"effective":"now","idempotencyKey":key})).await?;
        commerce::completed(&result)?;
        // A durable operation receipt proves that an update was attempted, not
        // present paid capacity. Always inspect Stripe again after replay.
        let current = self.preview_workspace_seats(owner, count, now).await?;
        if current["status"] == "paid" {
            let mut payload = self
                .workspace_seat_payload(owner, &terms, Some(count))
                .await?;
            payload["syncScheduleOnly"] = json!(true);
            let result=self.native_payment(owner,&format!("{key}:future-phases"),"subscriptions.update",json!({"customerId":owner,"subscriptionId":sub["id"],"planId":terms.plan_id,"workspaceSeats":payload,"effective":"now","idempotencyKey":format!("{key}:future-phases")})).await?;
            commerce::completed(&result)?;
        }
        Ok(current)
    }
    pub async fn inspect_workspace_agreement(
        &self,
        owner: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        let current = self.workspace_agreement(owner, now).await?;
        let installed: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL",
        )
        .await?;
        let assignments: Vec<Value> = if installed {
            sqlx::query_scalar("SELECT jsonb_build_object('revision',revision,'planId',plan_id,'effectiveAt',effective_at,'endsAt',ends_at,'reason',reason,'createdAt',created_at) FROM zuse_brokeboy_workspace_agreements WHERE account_id=$1 ORDER BY revision DESC LIMIT 100").bind(owner).fetch_all(&self.pool).await?
        } else {
            vec![]
        };
        let paid = match &current {
            Some(terms) => {
                self.workspace_platform_paid(owner, &terms.plan_id, now)
                    .await?
            }
            None => false,
        };
        let end: Option<Option<i64>> = if installed {
            sqlx::query_scalar("SELECT ends_at FROM zuse_brokeboy_workspace_agreements WHERE account_id=$1 AND effective_at<=$2 ORDER BY effective_at DESC LIMIT 1").bind(owner).bind(now).fetch_optional(&self.pool).await?
        } else {
            None
        };
        let expired = end.flatten().is_some_and(|end| end <= now);
        Ok(
            json!({"agreement":current,"assignments":assignments,"platformActive":paid&&!expired,"status":if current.is_none(){"public-plans"}else if expired{"expired"}else if paid{"active"}else{"payment-required"},"allowedOffer":current.as_ref().map(|terms|terms.plan_id.clone())}),
        )
    }
    /// Operator-only assignment. Does not itself charge or rewrite subscriptions;
    /// the included machine minutes apply from the next projected period.
    pub async fn assign_workspace_agreement(
        &self,
        owner: &str,
        request: AgreementAssignment,
        preview: bool,
        now: i64,
    ) -> Result<Value, ApiError> {
        require_regular_terms(&request.agreement)?;
        if !owner.starts_with("organization:")
            || owner.len() <= 13
            || !request.agreement.valid()
            || request.effective_at < 0
            || request.expected_revision < 0
            || request
                .ends_at
                .is_some_and(|end| end <= request.effective_at)
            || request.idempotency_key.trim().is_empty()
            || request.idempotency_key.len() > 128
            || request.reason.trim().is_empty()
            || request.reason.len() > 1024
        {
            return Err(ApiError::bad_request("invalid_workspace_agreement"));
        }
        let native = self
            .native_for(owner)
            .await?
            .ok_or_else(|| ApiError::unavailable("embedded_billing_disabled"))?;
        let plan = native
            .engine
            .call("catalog.get", json!({"id":request.agreement.plan_id}))
            .await
            .map_err(failure)?;
        validate_plan(&request.agreement, &plan)?;
        let mut tx = self.owned_transaction(owner).await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68130))")
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        let payload = serde_json::to_value(&request)
            .map_err(|_| ApiError::bad_request("invalid_workspace_agreement"))?;
        let pending: Option<Value> = sqlx::query_scalar(
            "SELECT request FROM zuse_brokeboy_agreement_changes WHERE account_id=$1 FOR UPDATE",
        )
        .bind(owner)
        .fetch_optional(&mut *tx)
        .await?;
        if pending.as_ref().is_some_and(|p| p != &payload) {
            return Err(ApiError::conflict("workspace_agreement_change_pending"));
        }
        let previous:Option<(i64,Value)> = sqlx::query_as("SELECT revision,request FROM zuse_brokeboy_workspace_agreements WHERE account_id=$1 AND idempotency_key=$2").bind(owner).bind(&request.idempotency_key).fetch_optional(&mut *tx).await?;
        if let Some((revision, prior)) = previous {
            if prior != payload {
                return Err(ApiError::conflict("billing_idempotency_conflict"));
            }
            return Ok(json!({"revision":revision,"duplicate":true,"agreement":request.agreement}));
        }
        let revision:i64 = sqlx::query_scalar("SELECT COALESCE(MAX(revision),0) FROM zuse_brokeboy_workspace_agreements WHERE account_id=$1").bind(owner).fetch_one(&mut *tx).await?;
        if revision != request.expected_revision {
            return Err(ApiError::conflict("workspace_agreement_revision_conflict"));
        }
        if sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM zuse_brokeboy_workspace_agreements WHERE account_id=$1 AND effective_at=$2)").bind(owner).bind(request.effective_at).fetch_one(&mut *tx).await? {
            return Err(ApiError::conflict("workspace_agreement_effective_time_conflict"));
        }
        let terms = serde_json::to_value(&request.agreement)
            .map_err(|_| ApiError::bad_request("invalid_workspace_agreement"))?;
        let prior: Option<Value> =
            sqlx::query_scalar("SELECT terms FROM zuse_brokeboy_agreement_terms WHERE plan_id=$1")
                .bind(&request.agreement.plan_id)
                .fetch_optional(&mut *tx)
                .await?;
        if prior.as_ref().is_some_and(|p| p != &terms) {
            return Err(ApiError::conflict("workspace_agreement_terms_immutable"));
        }
        let subscriptions = native
            .engine
            .call("subscriptions.list", json!({"customerId":owner}))
            .await
            .map_err(failure)?;
        // Existing financial state must be changed through an explicit processor operation.
        // Never relabel an active subscription or silently switch its terms.
        let active: Vec<_> = subscriptions
            .as_array()
            .ok_or_else(|| ApiError::unavailable("invalid_billing_result"))?
            .iter()
            .filter(|s| {
                matches!(
                    s["status"].as_str(),
                    Some("active" | "trialing" | "past_due" | "paused" | "pending")
                )
            })
            .collect();
        if active.len() > 1 {
            return Err(ApiError::conflict(
                "billing_subscription_reconciliation_required",
            ));
        }
        let active_other = active
            .first()
            .is_some_and(|s| s["plan"]["id"] != request.agreement.plan_id);
        let mut processor_preview = Value::Null;
        if active_other {
            let sub = active[0];
            let renewal = sub["paidThrough"]
                .as_i64()
                .ok_or_else(|| ApiError::unavailable("invalid_billing_result"))?;
            if request.effective_at > now && request.effective_at != renewal {
                return Err(ApiError::bad_request(
                    "workspace_agreement_effective_date_requires_renewal",
                ));
            }
            let sub_id = text(sub, "id")?.to_owned();
            if preview {
                tx.commit().await?;
                processor_preview=native.engine.call("subscriptions.preview",json!({"customerId":owner,"subscriptionId":sub_id,"planId":request.agreement.plan_id,"workspaceSeats":self.workspace_seat_payload(owner,&request.agreement,None).await?,"prorationDate":request.effective_at.div_euclid(1000),"idempotencyKey":format!("agreement-preview:{}",request.idempotency_key)})).await.map_err(failure)?;
                return Ok(
                    json!({"preview":true,"revision":revision+1,"agreement":request.agreement,"effectiveAt":request.effective_at,"endsAt":request.ends_at,"processorPreview":processor_preview,"subscriptionChangeRequired":true}),
                );
            }
            let pending:Option<Value>=sqlx::query_scalar("SELECT request FROM zuse_brokeboy_agreement_changes WHERE account_id=$1 FOR UPDATE").bind(owner).fetch_optional(&mut *tx).await?;
            if pending.as_ref().is_some_and(|p| p != &payload) {
                return Err(ApiError::conflict("workspace_agreement_change_pending"));
            }
            sqlx::query("INSERT INTO zuse_brokeboy_agreement_changes(account_id,request,created_at) VALUES($1,$2,$3) ON CONFLICT DO NOTHING").bind(owner).bind(&payload).bind(now).execute(&mut *tx).await?;
            tx.commit().await?;
            let scheduled = request.effective_at > now;
            let method = if scheduled {
                "subscriptions.schedule"
            } else {
                "subscriptions.update"
            };
            let mut change = json!({"customerId":owner,"subscriptionId":sub_id,"planId":request.agreement.plan_id,"idempotencyKey":format!("agreement-change:{}",request.idempotency_key)});
            let seats = self
                .workspace_seat_payload(owner, &request.agreement, None)
                .await?;
            if !seats.is_null() {
                change["workspaceSeats"] = seats;
            }
            if !scheduled {
                change["effective"] = json!("now");
                change["prorationDate"] = json!(request.effective_at.div_euclid(1000));
            }
            if scheduled {
                change["phases"] = json!([{"planId":request.agreement.plan_id,"iterations":1}]);
            }
            let operation = self
                .native_payment(
                    owner,
                    &format!("agreement-change:{}", request.idempotency_key),
                    method,
                    change,
                )
                .await?;
            commerce::completed(&operation)?;
            tx = self.owned_transaction(owner).await?;
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68130))")
                .bind(owner)
                .execute(&mut *tx)
                .await?;
        }
        if !preview {
            sqlx::query("INSERT INTO zuse_brokeboy_agreement_terms(plan_id,terms,created_at) VALUES($1,$2,$3) ON CONFLICT DO NOTHING").bind(&request.agreement.plan_id).bind(&terms).bind(now).execute(&mut *tx).await?;
            let saved: Value = sqlx::query_scalar(
                "SELECT terms FROM zuse_brokeboy_agreement_terms WHERE plan_id=$1",
            )
            .bind(&request.agreement.plan_id)
            .fetch_one(&mut *tx)
            .await?;
            if saved != terms {
                return Err(ApiError::conflict("workspace_agreement_terms_immutable"));
            }
            sqlx::query("INSERT INTO zuse_brokeboy_workspace_agreements(account_id,revision,plan_id,effective_at,ends_at,idempotency_key,request,reason,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)").bind(owner).bind(revision+1).bind(&request.agreement.plan_id).bind(request.effective_at).bind(request.ends_at).bind(&request.idempotency_key).bind(&payload).bind(&request.reason).bind(now).execute(&mut *tx).await?;
        }
        if !preview {
            sqlx::query(
                "DELETE FROM zuse_brokeboy_agreement_changes WHERE account_id=$1 AND request=$2",
            )
            .bind(owner)
            .bind(&payload)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(
            json!({"processorPreview":processor_preview,"preview":preview,"revision":revision+1,"agreement":request.agreement,"effectiveAt":request.effective_at,"endsAt":request.ends_at,"subscriptions":subscriptions,"subscriptionChangeRequired":active_other}),
        )
    }
    pub(super) async fn subscription_terms(
        &self,
        owner: &str,
        plan: &Value,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    ) -> Result<Option<WorkspaceAgreement>, ApiError> {
        let installed: bool = sqlx::query_scalar(
            "SELECT to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL",
        )
        .fetch_one(&mut **tx)
        .await?;
        if !installed {
            return Ok(None);
        }
        let terms:Option<Value> = sqlx::query_scalar("SELECT t.terms FROM zuse_brokeboy_agreement_terms t WHERE t.plan_id=$2 AND EXISTS(SELECT 1 FROM zuse_brokeboy_workspace_agreements a WHERE a.account_id=$1 AND a.plan_id=t.plan_id)").bind(owner).bind(plan["id"].as_str().unwrap_or("")).fetch_optional(&mut **tx).await?;
        terms
            .map(|v| {
                serde_json::from_value(v)
                    .map_err(|_| ApiError::unavailable("workspace_agreement_invalid"))
            })
            .transpose()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    pub(crate) fn partner() -> WorkspaceAgreement {
        use zuse_protocol::workspace_agreement::{AgreementCapabilities, AgreementInterval};
        WorkspaceAgreement {
            max_concurrent_machines: None,
            seat_price_micros: None,
            seat_price_id: None,
            plan_id: "partner-v1".into(),
            name: "Partner".into(),
            price_micros: 73_125_000,
            interval: AgreementInterval::Month,
            included_machine_minutes: 50_000,
            capabilities: AgreementCapabilities {
                own_machines: true,
                byok: true,
                hosted_compute: true,
                hosted_models: true,
            },
        }
    }
    #[test]
    fn agreement_catalog_carries_price_but_never_a_grant() {
        let terms = partner();
        let mut plan = json!({"id":"partner-v1","currency":"usd","kind":"subscription","interval":"month","amount":"73.125","items":[],"public":false});
        assert!(validate_plan(&terms, &plan).is_ok());
        plan["items"] = json!([{"feature":CREDIT_WALLET,"included":"73.125","reset":"month"}]);
        assert!(validate_plan(&terms, &plan).is_err());
        plan["items"] = json!([]);
        plan["public"] = json!(true);
        assert!(validate_plan(&terms, &plan).is_err());
        plan["public"] = json!(false);
        plan["stripeMeterPriceIds"] = json!({"compute":"price"});
        assert!(validate_plan(&terms, &plan).is_err());
    }
}

impl crate::store::Store {
    pub async fn workspace_agreement_view(&self, owner: &str, now: i64) -> Result<Value, ApiError> {
        self.billing
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_billing_writes_disabled"))?
            .inspect_workspace_agreement(owner, now)
            .await
    }
    pub async fn require_workspace_platform(
        &self,
        owner: &str,
        capability: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        if matches!(
            capability,
            "own-machines" | "byok" | "hosted-compute" | "hosted-models"
        ) {
            if let Some(org) = owner.strip_prefix("organization:") {
                crate::routes::workspace_administration::require_open(&self.pool, org).await?;
            }
        }
        self.billing
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_billing_writes_disabled"))?
            .require_workspace_capability(owner, capability, now)
            .await
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;
    #[test]
    fn new_offers_exclude_seat_pricing_but_legacy_terms_remain_decodable() {
        let mut historical = super::tests::partner();
        historical.plan_id = "legacy-seat-plan".into();
        historical.seat_price_id = Some("price_legacy".into());
        historical.seat_price_micros = Some(5_000_000);
        let decoded: WorkspaceAgreement =
            serde_json::from_value(serde_json::to_value(&historical).unwrap()).unwrap();
        assert!(decoded.valid());
        assert_eq!(
            require_regular_terms(&decoded).unwrap_err().code,
            "workspace_seat_pricing_unavailable"
        );
        require_regular_terms(&super::tests::partner()).unwrap();
        require_regular_catalog(&json!({"plans":[{"id":"partner","amount":"30"}]})).unwrap();
        assert!(
            require_regular_catalog(
                &json!({"plans":[{"id":"enterprise","seatPriceId":"price_seat"}]})
            )
            .is_err()
        );
    }
}
