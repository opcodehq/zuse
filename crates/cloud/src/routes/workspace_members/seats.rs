use super::*;

impl crate::store::Store {
    /// Operator-only, explicit migration of an existing ownerless organization.
    /// This is never called automatically on sign-in or by an HTTP member mutation.
    pub async fn bootstrap_workspace_owner(
        &self,
        organization: &str,
        membership: &str,
        expected_role: &str,
        reason: &str,
    ) -> Result<Value, ApiError> {
        if expected_role != "admin" || reason.trim().is_empty() || reason.len() > 1024 {
            return Err(ApiError::bad_request("invalid_workspace_owner_bootstrap"));
        }
        let api = self
            .workspace_directory
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("organizations_not_configured"))?;
        let pool = self
            .workspace_writer
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))?;
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("organization:{organization}"))
            .execute(&mut *tx)
            .await?;
        let prior:Option<(String,String,String)>=sqlx::query_as("SELECT membership_id,expected_role,reason FROM zuse_workspace_owner_bootstraps WHERE organization_id=$1").bind(organization).fetch_optional(&mut *tx).await?;
        if prior
            .as_ref()
            .is_some_and(|(m, r, why)| m != membership || r != expected_role || why != reason)
        {
            return Err(ApiError::conflict("workspace_owner_bootstrap_conflict"));
        }
        let roster = api.members(organization).await?;
        let target = roster
            .iter()
            .find(|m| {
                m.id == membership
                    && m.organization_id == organization
                    && m.status == "active"
                    && !m.directory_managed
            })
            .ok_or_else(|| ApiError::not_found("workspace_member_not_found"))?;
        if target.role.slug == "owner" && prior.is_some() {
            sqlx::query("UPDATE zuse_workspace_owner_bootstraps SET state='complete' WHERE organization_id=$1").bind(organization).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(json!({"bootstrapped":true,"duplicate":true,"membershipId":membership}));
        }
        if target.role.slug != expected_role
            || roster.iter().any(|m| {
                m.organization_id == organization && m.status == "active" && m.role.slug == "owner"
            })
        {
            return Err(ApiError::conflict("workspace_owner_bootstrap_precondition"));
        }
        sqlx::query("INSERT INTO zuse_workspace_owner_bootstraps(organization_id,membership_id,expected_role,reason,created_at) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING").bind(organization).bind(membership).bind(expected_role).bind(reason).bind(chrono::Utc::now().timestamp_millis()).execute(&mut *tx).await?;
        tx.commit().await?;
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("organization:{organization}"))
            .execute(&mut *tx)
            .await?;
        let roster = api.members(organization).await?;
        if roster.iter().any(|m| {
            m.organization_id == organization
                && m.status == "active"
                && m.role.slug == "owner"
                && m.id != membership
        }) {
            return Err(ApiError::conflict("workspace_owner_bootstrap_precondition"));
        }
        let current = roster
            .iter()
            .find(|m| {
                m.id == membership && m.status == "active" && m.organization_id == organization
            })
            .ok_or_else(|| ApiError::conflict("workspace_owner_bootstrap_precondition"))?;
        if current.directory_managed || !matches!(current.role.slug.as_str(), "admin" | "owner") {
            return Err(ApiError::conflict("workspace_owner_bootstrap_precondition"));
        }
        if current.role.slug != "owner" {
            api.request(
                reqwest::Method::PUT,
                api.endpoint(&["user_management", "organization_memberships", membership]),
                Some(json!({"role_slug":"owner"})),
            )
            .await?;
        }
        sqlx::query(
            "UPDATE zuse_workspace_owner_bootstraps SET state='complete' WHERE organization_id=$1",
        )
        .bind(organization)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(json!({"bootstrapped":true,"membershipId":membership}))
    }
}

/// Runtime and HTTP content gates share membership-specific paid seat grants.
pub(crate) async fn require_workspace_seat(
    pool: &sqlx::PgPool,
    organization: &str,
    membership: &str,
    now: i64,
) -> Result<(), ApiError> {
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if !installed {
        return Ok(());
    }
    let plan:Option<(String,Value)>=sqlx::query_as("SELECT a.plan_id,t.terms FROM zuse_brokeboy_workspace_agreements a JOIN zuse_brokeboy_agreement_terms t USING(plan_id) WHERE a.account_id=$1 AND a.effective_at<=$2 ORDER BY a.effective_at DESC LIMIT 1").bind(format!("organization:{organization}")).bind(now).fetch_optional(pool).await?;
    let Some((plan, terms)) = plan else {
        return Ok(());
    };
    if terms["seatPriceMicros"].is_null() {
        return Ok(());
    }
    let paid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_workspace_seat_grants WHERE organization_id=$1 AND membership_id=$2 AND plan_id=$3)").bind(organization).bind(membership).bind(plan).fetch_one(pool).await?;
    if paid {
        Ok(())
    } else {
        Err(ApiError::forbidden("workspace_seat_payment_pending"))
    }
}
impl crate::store::Store {
    pub async fn reconcile_workspace_seats(&self) -> Result<usize, ApiError> {
        use sha2::{Digest, Sha256};
        let (Some(pool), Some(api), Some(billing)) = (
            &self.workspace_writer,
            &self.workspace_directory,
            &self.billing,
        ) else {
            return Ok(0);
        };
        let installed:bool=sqlx::query_scalar("SELECT to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL AND to_regclass('zuse_workspace_seat_grants') IS NOT NULL").fetch_one(pool).await?;
        if !installed {
            return Ok(0);
        }
        let organizations:Vec<String>=sqlx::query_scalar("SELECT DISTINCT substring(a.account_id from 14) FROM zuse_brokeboy_workspace_agreements a JOIN zuse_brokeboy_agreement_terms t USING(plan_id) WHERE a.account_id LIKE 'organization:%' AND t.terms->>'seatPriceMicros' IS NOT NULL").fetch_all(pool).await?;
        let mut reconciled = 0;
        for organization in organizations {
            let billing_now = chrono::Utc::now().timestamp_millis();
            let result:Result<bool,ApiError>=async {
            let owner = format!("organization:{organization}");
            let Some(terms) = billing
                .workspace_agreement(&owner, billing_now)
                .await?
                .filter(|terms| terms.seat_price_micros.is_some())
            else {
                return Ok(false);
            };
            let mut connection = transition::locked(pool, &organization).await?;
            sqlx::query("SELECT pg_advisory_lock(hashtextextended($1,68149))")
                .bind(&owner).execute(&mut *connection).await?;
            // Closing rejects new seat charges and admissions.
            if let Err(error) = super::workspace_administration::require_open(pool, &organization).await {
                if error.code == "workspace_closing" { return Ok(false); }
                return Err(error);
            }
            let roster = api.members(&organization).await?;
            let mut members: Vec<String> = roster
                .iter()
                .filter(|m| {
                    m.organization_id == organization
                        && m.status == "active"
                        && WorkspaceRole::parse(&m.role.slug).is_some_and(|r| r.billable_seat())
                })
                .map(|m| m.id.clone())
                .collect();
            members.sort();
            members.dedup();
            let mut tx = sqlx::Acquire::begin(&mut *connection).await?;
            let intents:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(i) FROM zuse_workspace_seat_intents i WHERE organization_id=$1 AND state IN ('pending','paid') ORDER BY created_at,operation_key").bind(&organization).fetch_all(&mut *tx).await?;
            let mut pending = None;
            for intent in intents {
                let target = intent["membership_id"].as_str().unwrap_or("");
                let already_applied = roster.iter().any(|m| {
                    m.organization_id == organization
                        && m.id == target
                        && m.status == "active"
                        && Some(m.role.slug.as_str()) == intent["requested_role"].as_str()
                });
                let quote_at=intent["created_at"].as_i64().unwrap_or(0);
                let quote_expired=quote_at.div_euclid(300_000)!=billing_now.div_euclid(300_000);
                let submitted:bool=if quote_expired {sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_brokeboy_checkout_requests WHERE account_id=$1 AND idempotency_key=$2 AND method='subscriptions.update')").bind(&owner).bind(intent["operation_key"].as_str()).fetch_one(&mut *tx).await?}else{false};
                let state = if already_applied {
                    Some("applied")
                } else if intent["plan_id"] != terms.plan_id
                    || !seat_intent_current(&intent, &roster, billing_now)
                    || (quote_expired && !submitted)
                {
                    Some("cancelled")
                } else {
                    None
                };
                if let Some(state) = state {
                    sqlx::query(
                        "UPDATE zuse_workspace_seat_intents SET state=$2 WHERE operation_key=$1",
                    )
                    .bind(intent["operation_key"].as_str())
                    .bind(state)
                    .execute(&mut *tx)
                    .await?;
                } else if pending.is_none() {
                    pending = Some(intent);
                }
            }
            sqlx::query("DELETE FROM zuse_workspace_seat_grants WHERE organization_id=$1 AND (NOT membership_id=ANY($2) OR plan_id<>$3)").bind(&organization).bind(&members).bind(&terms.plan_id).execute(&mut *tx).await?;
            let roster_hash = membership_roster_hash(&roster);
            let revision:i64=sqlx::query_scalar("INSERT INTO zuse_workspace_seat_revisions(organization_id,revision,roster_hash) VALUES($1,1,$2) ON CONFLICT(organization_id) DO UPDATE SET revision=CASE WHEN zuse_workspace_seat_revisions.roster_hash=EXCLUDED.roster_hash THEN zuse_workspace_seat_revisions.revision ELSE zuse_workspace_seat_revisions.revision+1 END,roster_hash=EXCLUDED.roster_hash RETURNING revision").bind(&organization).bind(&roster_hash).fetch_one(&mut *tx).await?;
            let desired = seat_reconciliation_target(members.len(), pending.is_some())?;
            let key = pending
                .as_ref()
                .and_then(|intent| intent["operation_key"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    format!(
                        "seat-roster:{:x}",
                        Sha256::digest(
                            format!("{owner}:{revision}:{}:{}", terms.plan_id, members.join(","))
                                .as_bytes()
                        )
                    )
                });
            tx.commit().await?;
            let result = billing
                .apply_workspace_seats(
                    &owner,
                    u32::try_from(desired)
                        .map_err(|_| ApiError::conflict("workspace_member_limit"))?,
                    &key,
                    pending.as_ref().and_then(|intent|intent["created_at"].as_i64()).unwrap_or(billing_now),
                )
                .await?;
            if let Some(intent) = pending.as_ref().filter(|_| {
                result["status"] == "paid"
                    && result["paidSeatQuantity"].as_u64().unwrap_or(0) >= desired as u64
            }) {
                let fresh = api.members(&organization).await?;
                let admission_now=chrono::Utc::now().timestamp_millis();
                if billing
                    .workspace_agreement(&owner, admission_now)
                    .await?
                    .is_some_and(|current| current.plan_id == terms.plan_id)
                    && seat_intent_current(intent, &fresh, admission_now)
                {
                    let target = intent["membership_id"].as_str().unwrap();
                    transition::apply_paid_role(&mut connection, api, intent, &fresh, admission_now).await?;
                    sqlx::query("UPDATE zuse_workspace_seat_intents SET state='applied' WHERE operation_key=$1").bind(&key).execute(&mut *connection).await?;
                    members.push(target.to_owned());
                    members.sort();
                    members.dedup();
                } else {
                    sqlx::query("UPDATE zuse_workspace_seat_intents SET state='cancelled' WHERE operation_key=$1").bind(&key).execute(&mut *connection).await?;
                }
            }
            let mut tx = sqlx::Acquire::begin(&mut *connection).await?;
            let paid = result["paidSeatQuantity"].as_u64().unwrap_or(0) as usize;
            if result["paidSeatQuantity"].is_u64() {
                let existing:Vec<String>=sqlx::query_scalar("SELECT membership_id FROM zuse_workspace_seat_grants WHERE organization_id=$1 ORDER BY ordinal").bind(&organization).fetch_all(&mut *tx).await?;
                let mut eligible = existing;
                for member in &members {
                    if !eligible.contains(member) {
                        eligible.push(member.clone())
                    }
                }
                let allowed: Vec<String> = eligible.into_iter().take(paid).collect();
                sqlx::query("DELETE FROM zuse_workspace_seat_grants WHERE organization_id=$1 AND NOT membership_id=ANY($2)").bind(&organization).bind(&allowed).execute(&mut *tx).await?;
                let mut ordinal:i64=sqlx::query_scalar("SELECT COALESCE(MAX(ordinal),-1) FROM zuse_workspace_seat_grants WHERE organization_id=$1").bind(&organization).fetch_one(&mut *tx).await?;
                for member in allowed {
                    ordinal += 1;
                    sqlx::query("INSERT INTO zuse_workspace_seat_grants(organization_id,membership_id,plan_id,ordinal) VALUES($1,$2,$3,$4) ON CONFLICT(organization_id,membership_id) DO NOTHING").bind(&organization).bind(member).bind(&terms.plan_id).bind(ordinal).execute(&mut *tx).await?;
                }
            }
            tx.commit().await?;
            Ok(true)
            }.await;
            match result {
                Ok(true) => reconciled += 1,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(code = error.code, "Workspace seat reconciliation deferred")
                }
            }
        }
        Ok(reconciled)
    }
}

pub(super) fn membership_roster_hash(
    members: &[crate::github::native::organizations::Member],
) -> String {
    use sha2::{Digest, Sha256};
    let mut rows: Vec<String> = members
        .iter()
        .map(|m| {
            format!(
                "{}:{}:{}:{}:{}:{}",
                m.organization_id, m.id, m.user_id, m.status, m.role.slug, m.directory_managed
            )
        })
        .collect();
    rows.sort();
    format!("{:x}", Sha256::digest(rows.join("\n").as_bytes()))
}
fn seat_intent_current(
    intent: &Value,
    members: &[crate::github::native::organizations::Member],
    now: i64,
) -> bool {
    let Some(role) = intent["requested_role"]
        .as_str()
        .and_then(WorkspaceRole::parse)
    else {
        return false;
    };
    let org = intent["organization_id"].as_str().unwrap_or("");
    intent["expires_at"].as_i64().is_some_and(|end| end > now)
        && intent["roster_hash"] == membership_roster_hash(members)
        && members.iter().any(|m| {
            m.organization_id == org
                && m.user_id == intent["actor_id"].as_str().unwrap_or("")
                && m.id == intent["actor_membership_id"].as_str().unwrap_or("")
                && m.status == "active"
                && m.role.slug == intent["actor_role"].as_str().unwrap_or("")
                && WorkspaceRole::parse(&m.role.slug).is_some_and(|r| r.can_manage())
                && (role != WorkspaceRole::Owner || m.role.slug == "owner")
        })
        && members.iter().any(|m| {
            m.organization_id == org
                && m.id == intent["membership_id"].as_str().unwrap_or("")
                && m.status == "active"
                && m.role.slug == intent["expected_role"].as_str().unwrap_or("")
                && !m.directory_managed
        })
}

fn seat_reconciliation_target(active: usize, pending_promotion: bool) -> Result<usize, ApiError> {
    active
        .checked_add(usize::from(pending_promotion))
        .ok_or_else(|| ApiError::conflict("workspace_member_limit"))
}
#[cfg(test)]
mod seat_intent_regressions {
    use super::*;
    use crate::github::native::organizations::Member;
    fn member(id: &str, user: &str, role: &str) -> Member {
        serde_json::from_value(json!({"id":id,"user_id":user,"organization_id":"team","status":"active","role":{"slug":role}})).unwrap()
    }
    #[test]
    fn pending_promotion_does_not_downgrade_its_funded_capacity() {
        assert_eq!(seat_reconciliation_target(2, true).unwrap(), 3);
        assert_eq!(seat_reconciliation_target(3, false).unwrap(), 3);
        assert_eq!(seat_reconciliation_target(2, false).unwrap(), 2);
    }
    #[test]
    fn changed_roster_and_expired_or_changed_authority_cancel_promotion() {
        let mut members = vec![
            member("owner", "alice", "owner"),
            member("target", "bob", "billing"),
        ];
        let intent = json!({"organization_id":"team","membership_id":"target","actor_id":"alice","actor_membership_id":"owner","actor_role":"owner","expected_role":"billing","requested_role":"member","expires_at":100,"roster_hash":membership_roster_hash(&members)});
        assert!(seat_intent_current(&intent, &members, 1));
        assert!(!seat_intent_current(&intent, &members, 100));
        members.push(member("new", "carol", "member"));
        assert!(!seat_intent_current(&intent, &members, 1));
        members.pop();
        members[0].role.slug = "member".into();
        assert!(!seat_intent_current(&intent, &members, 1));
        members[0].role.slug = "owner".into();
        members[1].id = "rejoined-target".into();
        assert!(!seat_intent_current(&intent, &members, 1));
    }
}
