//! Per-member monthly machine-minute limits inside a workspace's shared plan.
//!
//! Every member draws on the workspace's one subscription. Owners, admins and
//! billing members may cap how many machine minutes each member's computers
//! use per billing period: a workspace-wide default per member and per-member
//! overrides, off unless set (migration 0078). Usage is counted as settlement
//! records machine time, in the period's credit micros, and attributed to the
//! member who created the computer. A member at their limit cannot start or
//! resume computers and the runtime worker pauses only theirs; everyone else
//! keeps running on the workspace pool.
use super::{BillingControl, invalid};
use crate::{error::ApiError, store::Store};
use serde_json::Value;
use sqlx::{Postgres, Transaction};
use std::collections::HashMap;
use zuse_protocol::cloud_billing::{
    MemberLimit, MemberLimits, MemberLimitsUpdate, MemberMinutes, plans::MachineRate,
};

/// Migration 0078 is installed.
pub(super) async fn installed(db: &mut sqlx::PgConnection) -> Result<bool, ApiError> {
    Ok(
        sqlx::query_scalar("SELECT to_regclass('api_cloud_member_usage') IS NOT NULL")
            .fetch_one(db)
            .await?,
    )
}

/// The workspace default and overrides; `None` when nothing was ever set.
async fn policy(
    db: &mut sqlx::PgConnection,
    account: &str,
) -> Result<(i64, Option<i64>, Vec<MemberLimit>), ApiError> {
    let head: Option<(i64, Option<i64>)> = sqlx::query_as("SELECT revision,default_machine_minutes FROM api_cloud_member_limit_policies WHERE account_id=$1")
        .bind(account)
        .fetch_optional(&mut *db)
        .await?;
    let Some((revision, default)) = head else {
        return Ok((0, None, vec![]));
    };
    let rows: Vec<(String, Option<i64>)> = sqlx::query_as("SELECT membership_id,machine_minutes FROM api_cloud_member_limits WHERE account_id=$1 ORDER BY membership_id")
        .bind(account)
        .fetch_all(&mut *db)
        .await?;
    let overrides = rows
        .into_iter()
        .map(|(membership_id, machine_minutes)| MemberLimit {
            membership_id,
            machine_minutes,
        })
        .collect();
    Ok((revision, default, overrides))
}

fn limit_for(default: Option<i64>, overrides: &[MemberLimit], membership: &str) -> Option<i64> {
    match overrides.iter().find(|o| o.membership_id == membership) {
        Some(o) => o.machine_minutes,
        None => default,
    }
}

/// Whether `used` credit micros reach a limit of `limit` machine minutes.
/// A limit of zero minutes allows no usage at all.
fn at_limit(pricing: MachineRate, limit: Option<i64>, used: i64) -> bool {
    limit.is_some_and(|minutes| used >= pricing.machine_minutes_micros(minutes))
}

/// The account's current billing period id, if any.
async fn current_period(
    db: &mut sqlx::PgConnection,
    account: &str,
    now: i64,
) -> Result<Option<(String, MachineRate)>, ApiError> {
    Ok(sqlx::query_as::<_, (String, String)>("SELECT period_id,price_catalog_version FROM api_cloud_billing_periods WHERE account_id=$1 AND period_start<=$2 AND period_end>$2 ORDER BY period_start DESC LIMIT 1")
        .bind(account)
        .bind(now)
        .fetch_optional(db)
        .await?.map(|(id, version)| (id, super::plans::catalog_rate(&version))))
}

/// Whether a member has used their limit this period. Computed from the
/// limits and the member's recorded usage, so a limit change applies at once.
pub(crate) async fn reached(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    membership: &str,
    now: i64,
) -> Result<bool, ApiError> {
    if !installed(&mut **tx).await? {
        return Ok(false);
    }
    let (_, default, overrides) = policy(&mut **tx, account).await?;
    let limit = limit_for(default, &overrides, membership);
    if limit.is_none() {
        return Ok(false);
    }
    let Some((period, pricing)) = current_period(&mut **tx, account, now).await? else {
        return Ok(false);
    };
    let used: Option<i64> = sqlx::query_scalar(
        "SELECT used_micros FROM api_cloud_member_usage WHERE period_id=$1 AND membership_id=$2",
    )
    .bind(&period)
    .bind(membership)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(at_limit(pricing, limit, used.unwrap_or(0)))
}

/// Apply the change to a member's settled machine time and refresh their hold.
pub(crate) async fn record(
    tx: &mut Transaction<'_, Postgres>,
    period: &str,
    pricing: MachineRate,
    account: &str,
    membership: &str,
    micros: i64,
    now: i64,
) -> Result<(), ApiError> {
    if !account.starts_with("organization:") || !installed(&mut **tx).await? {
        return Ok(());
    }
    let (_, default, overrides) = policy(&mut **tx, account).await?;
    let limit = limit_for(default, &overrides, membership);
    let used: i64 = sqlx::query_scalar("INSERT INTO api_cloud_member_usage(period_id,membership_id,account_id,used_micros,held,updated_at) VALUES($1,$2,$3,GREATEST($4::bigint,0),false,$5) ON CONFLICT(period_id,membership_id) DO UPDATE SET used_micros=GREATEST(api_cloud_member_usage.used_micros+$4,0),updated_at=EXCLUDED.updated_at RETURNING used_micros")
        .bind(period)
        .bind(membership)
        .bind(account)
        .bind(micros)
        .bind(now)
        .fetch_one(&mut **tx)
        .await?;
    sqlx::query("UPDATE api_cloud_member_usage SET held=$3 WHERE period_id=$1 AND membership_id=$2 AND held IS DISTINCT FROM $3")
        .bind(period)
        .bind(membership)
        .bind(at_limit(pricing, limit, used))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Recompute every member hold of the current period after the limits change.
/// Members with running computers but no usage yet get a row, so a limit of
/// zero pauses them too.
async fn refresh(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    now: i64,
) -> Result<(), ApiError> {
    let Some((period, pricing)) = current_period(&mut **tx, account, now).await? else {
        return Ok(());
    };
    sqlx::query("INSERT INTO api_cloud_member_usage(period_id,membership_id,account_id,used_micros,held,updated_at) SELECT DISTINCT $1,w.request_config#>>'{sharingPolicy,creatorMembershipId}',$2,0::bigint,false,$3 FROM api_cloud_workspaces w WHERE w.account_id=$2 AND w.desired_state='ready' AND w.request_config#>>'{sharingPolicy,creatorMembershipId}' IS NOT NULL ON CONFLICT DO NOTHING")
        .bind(&period)
        .bind(account)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    let (_, default, overrides) = policy(&mut **tx, account).await?;
    let rows: Vec<(String, i64, bool)> = sqlx::query_as(
        "SELECT membership_id,used_micros,held FROM api_cloud_member_usage WHERE period_id=$1",
    )
    .bind(&period)
    .fetch_all(&mut **tx)
    .await?;
    for (membership, used, held) in rows {
        let next = at_limit(pricing, limit_for(default, &overrides, &membership), used);
        if next != held {
            sqlx::query("UPDATE api_cloud_member_usage SET held=$3,updated_at=$4 WHERE period_id=$1 AND membership_id=$2")
                .bind(&period)
                .bind(&membership)
                .bind(next)
                .bind(now)
                .execute(&mut **tx)
                .await?;
        }
    }
    Ok(())
}

impl BillingControl {
    /// Replace the per-member limits of a workspace. Route access already
    /// requires an owner, admin or billing member of that workspace.
    pub async fn set_member_limits(
        &self,
        owner: &str,
        actor: &str,
        request: &MemberLimitsUpdate,
        now: i64,
    ) -> Result<(), ApiError> {
        if !owner.starts_with("organization:") {
            return Err(ApiError::bad_request("workspace_scope_required"));
        }
        if !request.valid() {
            return Err(ApiError::bad_request("invalid_member_limits"));
        }
        let mut tx = self.owned_transaction(owner).await?;
        if !installed(&mut tx).await? {
            return Err(ApiError::unavailable("member_limits_unavailable"));
        }
        // Serialize with settlement of this account's usage.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68130))")
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        let (revision, _, _) = policy(&mut tx, owner).await?;
        if revision != request.expected_revision {
            return Err(ApiError::conflict("member_limits_changed"));
        }
        sqlx::query("INSERT INTO api_cloud_member_limit_policies(account_id,revision,default_machine_minutes,updated_by,updated_at) VALUES($1,$2,$3,$4,$5) ON CONFLICT(account_id) DO UPDATE SET revision=EXCLUDED.revision,default_machine_minutes=EXCLUDED.default_machine_minutes,updated_by=EXCLUDED.updated_by,updated_at=EXCLUDED.updated_at")
            .bind(owner)
            .bind(revision + 1)
            .bind(request.default_machine_minutes)
            .bind(actor)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM api_cloud_member_limits WHERE account_id=$1")
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        for o in &request.overrides {
            sqlx::query("INSERT INTO api_cloud_member_limits(account_id,membership_id,machine_minutes) VALUES($1,$2,$3)")
                .bind(owner)
                .bind(&o.membership_id)
                .bind(o.machine_minutes)
                .execute(&mut *tx)
                .await?;
        }
        refresh(&mut tx, owner, now).await?;
        tx.commit().await?;
        Ok(())
    }
}

impl Store {
    /// The workspace's per-member limits and this period's usage per member.
    pub async fn member_limits(&self, owner: &str, now: i64) -> Result<MemberLimits, ApiError> {
        if !owner.starts_with("organization:") {
            return Ok(MemberLimits::default());
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        if !installed(&mut tx).await? {
            tx.commit().await?;
            return Ok(MemberLimits::default());
        }
        let (revision, default, overrides) = policy(&mut tx, owner).await?;
        let mut used: HashMap<String, i64> = HashMap::new();
        let current = current_period(&mut tx, owner, now).await?;
        let pricing = current.as_ref().map_or_else(MachineRate::default, |p| p.1);
        if let Some((period, _)) = current {
            let rows: Vec<(String, i64)> = sqlx::query_as(
                "SELECT membership_id,used_micros FROM api_cloud_member_usage WHERE period_id=$1",
            )
            .bind(&period)
            .fetch_all(&mut *tx)
            .await?;
            used.extend(rows);
        }
        tx.commit().await?;
        for o in &overrides {
            used.entry(o.membership_id.clone()).or_insert(0);
        }
        let mut usage: Vec<MemberMinutes> = used
            .into_iter()
            .map(|(membership_id, micros)| {
                let limit = limit_for(default, &overrides, &membership_id);
                MemberMinutes {
                    used_machine_minutes: pricing.credit_machine_minutes(micros),
                    limit_machine_minutes: limit,
                    limited: at_limit(pricing, limit, micros),
                    membership_id,
                }
            })
            .collect();
        usage.sort_by(|a, b| {
            b.used_machine_minutes
                .cmp(&a.used_machine_minutes)
                .then_with(|| a.membership_id.cmp(&b.membership_id))
        });
        Ok(MemberLimits {
            revision,
            default_machine_minutes: default,
            overrides,
            usage,
        })
    }
    pub async fn set_member_limits(
        &self,
        owner: &str,
        actor: &str,
        request: MemberLimitsUpdate,
        now: i64,
    ) -> Result<MemberLimits, ApiError> {
        self.billing
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_billing_writes_disabled"))?
            .set_member_limits(owner, actor, &request, now)
            .await?;
        self.member_limits(owner, now).await
    }
}

/// The member who created a usage resource, for attribution. Only cloud
/// computers record their creator; builds and storage stay unattributed.
pub(crate) async fn creator(
    tx: &mut Transaction<'_, Postgres>,
    resource: &Value,
) -> Result<Option<String>, ApiError> {
    if resource["kind"] != "workspace" {
        return Ok(None);
    }
    let id = resource["id"].as_str().ok_or_else(invalid)?;
    Ok(sqlx::query_scalar("SELECT request_config#>>'{sharingPolicy,creatorMembershipId}' FROM api_cloud_workspaces WHERE workspace_id=$1")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .flatten())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_are_off_until_set_and_zero_allows_nothing() {
        let at_limit = |limit, used| at_limit(MachineRate::default(), limit, used);
        assert!(!at_limit(None, i64::MAX));
        assert!(at_limit(Some(0), 0));
        // 9,600 machine minutes are $20 of machine time.
        assert!(!at_limit(Some(9_600), 19_999_999));
        assert!(at_limit(Some(9_600), 20_000_000));
        let overrides = [MemberLimit {
            membership_id: "om_a".into(),
            machine_minutes: None,
        }];
        assert_eq!(limit_for(Some(10), &overrides, "om_a"), None);
        assert_eq!(limit_for(Some(10), &overrides, "om_b"), Some(10));
    }
}

#[cfg(test)]
mod pg_tests {
    use super::*;
    use crate::billing::corrections::MachineTimeCredit;
    use crate::billing::settlement::{UsageIdentity, settle_segment};
    use serde_json::json;
    use sqlx::PgPool;

    const HOUR: i64 = 3_600_000;
    const OWNER: &str = "organization:team";

    async fn settle(pool: &PgPool, workspace: &str, entry: &str, at: i64, hours: i64) {
        let p: Value = sqlx::query_scalar(
            "SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE account_id=$1",
        )
        .bind(OWNER)
        .fetch_one(pool)
        .await
        .unwrap();
        let resource =
            json!({"accountId":OWNER,"kind":"workspace","id":workspace,"createdAt":0,"config":{}});
        let mut tx = pool.begin().await.unwrap();
        settle_segment(
            &mut tx,
            &resource,
            UsageIdentity {
                provider: "boxd",
                entry,
                event: entry,
                execution: entry,
                machine: None,
                awake_ms: Some(hours * HOUR),
                excluded: None,
            },
            &p,
            at - HOUR,
            at,
            1_000,
            4,
            16 << 30,
            at,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    async fn member_capacity(pool: &PgPool, membership: &str, at: i64) -> Result<(), ApiError> {
        let mut tx = pool.begin().await.unwrap();
        let result =
            crate::billing::require_member_capacity(&mut tx, OWNER, Some(membership), at).await;
        tx.rollback().await.unwrap();
        result
    }

    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn member_limits_pause_only_that_member_and_reset_with_changes() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
            .expect("isolated localhost PostgreSQL required");
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("127.0.0.1" | "localhost" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("member_limits_{}", uuid::Uuid::new_v4().simple());
        sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let mut scoped = reqwest::Url::parse(&url).unwrap();
        scoped
            .query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        let pool = PgPool::connect(scoped.as_str()).await.unwrap();
        let wakeups = include_str!("../../migrations/0043_work_wakeups.sql");
        let notify = &wakeups[..wakeups.find("END $body$;").unwrap() + "END $body$;".len()];
        for sql in [
            include_str!("../../migrations/0000_application.sql"),
            include_str!("../../migrations/0001_control_plane.sql"),
            notify,
            include_str!("../../migrations/0054_machine_minute_plans.sql"),
            include_str!("../../migrations/0078_member_minute_limits.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        let now = chrono::Utc::now().timestamp_millis();
        // One Cloud period for the whole workspace: 9,600 machine minutes.
        sqlx::query("INSERT INTO api_cloud_billing_periods(period_id,account_id,provider_subscription_id,billing_provider,status,currency,period_start,period_end,base_price_micros,included_provider_cost_micros,markup_basis_points,price_catalog_version,overage_cap_micros,created_at,updated_at,plan_id) VALUES('p-team',$1,'sub-team','stripe','active','USD',$2,$3,20000000,20000000,0,$4,25000000,0,0,'cloud')")
            .bind(OWNER)
            .bind(now - 24 * HOUR)
            .bind(now + 24 * HOUR)
            .bind(crate::billing::plans::CATALOG_VERSION)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('billing',$1,'rust',1,0)")
            .bind(OWNER)
            .execute(&pool)
            .await
            .unwrap();
        // Only the computers' creators matter here, not their projects.
        sqlx::raw_sql("DO $$ DECLARE c record; BEGIN FOR c IN SELECT conname FROM pg_constraint WHERE conrelid='api_cloud_workspaces'::regclass AND contype='f' LOOP EXECUTE format('ALTER TABLE api_cloud_workspaces DROP CONSTRAINT %I', c.conname); END LOOP; END $$")
            .execute(&pool)
            .await
            .unwrap();
        for (workspace, member) in [("ws-ada", "om_ada"), ("ws-bo", "om_bo")] {
            sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,idempotency_key,request_config,next_action_at,created_at,updated_at,last_activity_at) VALUES($1,$2,'p','b','boxd',$1,$1,$1,'main','ready','ready','ready',$1,$3,0,0,0,0)")
                .bind(workspace)
                .bind(OWNER)
                .bind(json!({"sharingPolicy":{"creatorSubject":member,"creatorMembershipId":member}}))
                .execute(&pool)
                .await
                .unwrap();
        }
        let store = Store::from_pool(pool.clone())
            .with_billing_control(BillingControl::from_pool(pool.clone(), vec![OWNER.into()]));

        // Off by default: usage is attributed but nothing limits it.
        settle(&pool, "ws-ada", "ada-1", now, 10).await; // 10 h × 4 = 2,400 min
        let limits = store.member_limits(OWNER, now).await.unwrap();
        assert_eq!(limits.revision, 0);
        assert_eq!(limits.usage[0].membership_id, "om_ada");
        assert_eq!(limits.usage[0].used_machine_minutes, 2_400);
        assert!(!limits.usage[0].limited);
        member_capacity(&pool, "om_ada", now).await.unwrap();

        // A 2,000-minute default limits Ada only; Bo has his own unlimited override.
        let update = MemberLimitsUpdate {
            expected_revision: 0,
            default_machine_minutes: Some(2_000),
            overrides: vec![MemberLimit {
                membership_id: "om_bo".into(),
                machine_minutes: None,
            }],
        };
        let limits = store
            .set_member_limits(OWNER, "user-owner", update.clone(), now)
            .await
            .unwrap();
        assert_eq!(limits.revision, 1);
        assert_eq!(
            member_capacity(&pool, "om_ada", now)
                .await
                .unwrap_err()
                .code,
            "cloud_member_limit_reached"
        );
        member_capacity(&pool, "om_bo", now).await.unwrap();
        let held: Vec<(String, bool)> = sqlx::query_as(
            "SELECT membership_id,held FROM api_cloud_member_usage ORDER BY membership_id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            held,
            vec![("om_ada".into(), true), ("om_bo".into(), false)],
            "only Ada's computers are held; Bo keeps running"
        );
        // The workspace plan itself is not held.
        let mut tx = pool.begin().await.unwrap();
        crate::billing::require_capacity(&mut tx, OWNER, now)
            .await
            .unwrap();
        tx.rollback().await.unwrap();

        // Stale revisions are rejected; raising Ada's own limit clears her hold.
        assert_eq!(
            store
                .set_member_limits(OWNER, "user-owner", update, now)
                .await
                .unwrap_err()
                .code,
            "member_limits_changed"
        );
        let update = MemberLimitsUpdate {
            expected_revision: 1,
            default_machine_minutes: Some(2_000),
            overrides: vec![
                MemberLimit {
                    membership_id: "om_bo".into(),
                    machine_minutes: None,
                },
                MemberLimit {
                    membership_id: "om_ada".into(),
                    machine_minutes: Some(5_000),
                },
            ],
        };
        store
            .set_member_limits(OWNER, "user-owner", update, now)
            .await
            .unwrap();
        member_capacity(&pool, "om_ada", now).await.unwrap();
        // Settled usage reaching her own limit holds her again.
        settle(&pool, "ws-ada", "ada-2", now, 11).await; // +2,640 min
        assert_eq!(
            member_capacity(&pool, "om_ada", now)
                .await
                .unwrap_err()
                .code,
            "cloud_member_limit_reached"
        );
        settle(&pool, "ws-bo", "bo-1", now, 18).await; // Stay within the workspace allowance.
        member_capacity(&pool, "om_bo", now).await.unwrap();
        let limits = store.member_limits(OWNER, now).await.unwrap();
        let ada = limits
            .usage
            .iter()
            .find(|u| u.membership_id == "om_ada")
            .unwrap();
        assert_eq!(
            (
                ada.used_machine_minutes,
                ada.limit_machine_minutes,
                ada.limited
            ),
            (5_040, Some(5_000), true)
        );
        let billing = BillingControl::from_pool(pool.clone(), vec![OWNER.into()]);
        let credit = MachineTimeCredit {
            entry_id: "ada-2".into(),
            awake_ms: HOUR,
        };
        billing
            .credit_machine_time(OWNER, "ada-credit", "test-credit", &[credit], true, now)
            .await
            .unwrap();
        member_capacity(&pool, "om_ada", now).await.unwrap();
        let limits = store.member_limits(OWNER, now).await.unwrap();
        let ada = limits
            .usage
            .iter()
            .find(|u| u.membership_id == "om_ada")
            .unwrap();
        assert_eq!(ada.used_machine_minutes, 4_800);
        assert!(!ada.limited);
        // Personal accounts and invalid input never reach the tables.
        assert_eq!(
            store.member_limits("user-solo", now).await.unwrap(),
            MemberLimits::default()
        );
        assert_eq!(
            store
                .set_member_limits(
                    OWNER,
                    "user-owner",
                    MemberLimitsUpdate {
                        expected_revision: 2,
                        default_machine_minutes: Some(-1),
                        overrides: vec![],
                    },
                    now
                )
                .await
                .unwrap_err()
                .code,
            "invalid_member_limits"
        );
        pool.close().await;
        sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }

    use crate::db::wake::{Wakeups, Work};
    use sqlx::postgres::PgPoolOptions;
    use std::time::Duration;

    const WAKE_STUB: &str = "CREATE TABLE api_cloud_billing_periods(period_id text PRIMARY KEY, account_id text NOT NULL, updated_at bigint NOT NULL DEFAULT 0); INSERT INTO api_cloud_billing_periods(period_id,account_id) VALUES('p1','organization:a'),('p2','organization:b');";

    fn wake_schema_pool(schema: &str, max: u32) -> PgPoolOptions {
        let scope = schema.to_owned();
        PgPoolOptions::new()
            .max_connections(max)
            .after_connect(move |c, _| {
                let scope = scope.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={scope}"))
                        .execute(c)
                        .await?;
                    Ok(())
                })
            })
    }

    async fn next(receiver: &mut tokio::sync::broadcast::Receiver<Work>) -> Option<Work> {
        tokio::time::timeout(Duration::from_millis(1500), receiver.recv())
            .await
            .ok()
            .map(Result::unwrap)
    }

    async fn quiet(receiver: &mut tokio::sync::broadcast::Receiver<Work>) {
        let got = tokio::time::timeout(Duration::from_millis(300), receiver.recv()).await;
        assert!(got.is_err(), "unexpected wakeup {got:?}");
    }

    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn member_hold_trigger_notifies_idle_sleep_only_when_the_hold_turns_on() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("member_wake_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let pool = wake_schema_pool(&schema, 2).connect(&url).await.unwrap();
        // Only the notify function from 0043; its other triggers need unrelated tables.
        let wakeups = include_str!("../../migrations/0043_work_wakeups.sql");
        let function = &wakeups[..wakeups.find("END $body$;").unwrap() + "END $body$;".len()];
        sqlx::raw_sql(function).execute(&pool).await.unwrap();
        sqlx::raw_sql(WAKE_STUB).execute(&pool).await.unwrap();
        sqlx::raw_sql(include_str!(
            "../../migrations/0078_member_minute_limits.sql"
        ))
        .execute(&pool)
        .await
        .unwrap();
        let listen = wake_schema_pool(&schema, 1).connect(&url).await.unwrap();
        let wakeups = Wakeups::listen_with(listen).await.unwrap();
        let mut receiver = wakeups.subscribe();

        // New usage rows below a limit never notify.
        sqlx::query("INSERT INTO api_cloud_member_usage(period_id,membership_id,account_id,used_micros,held,updated_at) VALUES('p1','om_a','organization:a',10,false,0),('p1','om_b','organization:a',0,false,0)")
            .execute(&pool)
            .await
            .unwrap();
        quiet(&mut receiver).await;
        // A row created already held (limit of zero) notifies.
        sqlx::query("INSERT INTO api_cloud_member_usage(period_id,membership_id,account_id,used_micros,held,updated_at) VALUES('p2','om_c','organization:b',0,true,0)")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(next(&mut receiver).await, Some(Work::IdleSleep));
        quiet(&mut receiver).await;

        // The hold statement settlement runs (member_limits.rs).
        let hold = |member: &'static str, value: bool| {
            sqlx::query("UPDATE api_cloud_member_usage SET held=$3 WHERE period_id=$1 AND membership_id=$2 AND held IS DISTINCT FROM $3")
                .bind("p1")
                .bind(member)
                .bind(value)
        };
        // Off -> on notifies once, and only after commit.
        let mut tx = pool.begin().await.unwrap();
        hold("om_a", true).execute(&mut *tx).await.unwrap();
        quiet(&mut receiver).await;
        tx.commit().await.unwrap();
        assert_eq!(next(&mut receiver).await, Some(Work::IdleSleep));
        quiet(&mut receiver).await;

        // Recomputing an unchanged hold, other columns and releasing stay silent.
        assert_eq!(
            hold("om_a", true)
                .execute(&pool)
                .await
                .unwrap()
                .rows_affected(),
            0
        );
        sqlx::query(
            "UPDATE api_cloud_member_usage SET used_micros=used_micros+5 WHERE period_id='p1'",
        )
        .execute(&pool)
        .await
        .unwrap();
        hold("om_a", false).execute(&pool).await.unwrap();
        quiet(&mut receiver).await;

        // A rolled-back hold is never announced; a later one is.
        let mut tx = pool.begin().await.unwrap();
        hold("om_b", true).execute(&mut *tx).await.unwrap();
        tx.rollback().await.unwrap();
        quiet(&mut receiver).await;
        hold("om_b", true).execute(&pool).await.unwrap();
        assert_eq!(next(&mut receiver).await, Some(Work::IdleSleep));

        drop(receiver);
        drop(wakeups);
        pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }
}
